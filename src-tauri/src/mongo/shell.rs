//! Shell de MongoDB de solo lectura: un subconjunto seguro de la sintaxis de mongosh.
//!
//! No se ejecuta JavaScript. El texto se analiza con un parser propio que solo reconoce valores literales
//! (objetos, arreglos, textos, números, expresiones regulares y constructores como `ObjectId("…")` o
//! `ISODate("…")`) y una lista cerrada de operaciones de lectura. Los valores se convierten a JSON extendido y
//! pasan por las mismas validaciones que la vista de colección (`query::parse_document` y `parse_pipeline`).

use std::time::Instant;

use mongodb::bson::{Bson, Document};
use serde::Serialize;
use serde_json::{json, Map, Number, Value};

use super::{browse, explain, query, MongoSession};

const MAX_INPUT: usize = 64 * 1024;
const MAX_DEPTH: usize = 64;
/// Documentos que se muestran por consulta (mongosh muestra 20 y pide escribir `it` para ver más).
const DEFAULT_BATCH: i64 = 50;
/// Valores distintos que devuelve `distinct`.
const MAX_DISTINCT: usize = 1000;

/// Métodos de escritura de mongosh: se reconocen para dar un mensaje claro en lugar de «no disponible».
const WRITE_METHODS: [&str; 17] = [
    "insertOne",
    "insertMany",
    "insert",
    "updateOne",
    "updateMany",
    "update",
    "replaceOne",
    "deleteOne",
    "deleteMany",
    "remove",
    "drop",
    "dropDatabase",
    "createIndex",
    "dropIndex",
    "findOneAndUpdate",
    "findOneAndDelete",
    "findOneAndReplace",
];

#[derive(Debug, PartialEq)]
pub enum Command {
    ShowDatabases,
    ShowCollections,
    Use(String),
    CurrentDb,
    CollectionNames,
    Find(FindCmd),
    Aggregate { collection: String, pipeline: Vec<Document>, explain: Option<String> },
    Count { collection: String, filter: Document },
    EstimatedCount { collection: String },
    Distinct { collection: String, field: String, filter: Document },
}

#[derive(Debug, PartialEq)]
pub struct FindCmd {
    pub collection: String,
    pub filter: Document,
    pub projection: Document,
    pub sort: Document,
    pub skip: u64,
    pub limit: Option<i64>,
    /// `findOne`: devuelve un documento (o `null`).
    pub one: bool,
    /// `.explain()`: nivel de detalle pedido.
    pub explain: Option<String>,
}

/// Resultado de una orden del shell, listo para dibujarse en la interfaz.
#[derive(Serialize, Debug)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShellOutput {
    /// Documentos como JSON extendido canónico.
    #[serde(rename_all = "camelCase")]
    Documents { documents: Vec<String>, has_more: bool, truncated: bool, elapsed_ms: u64 },
    /// Un valor suelto (número, arreglo, `null`…) como JSON extendido canónico.
    #[serde(rename_all = "camelCase")]
    Value { json: String, truncated: bool, elapsed_ms: u64 },
    /// Líneas de texto (`show dbs`, `show collections`, `db`).
    #[serde(rename_all = "camelCase")]
    Text { lines: Vec<String> },
    /// `use <base>`: la base actual cambia en la interfaz.
    #[serde(rename_all = "camelCase")]
    Use { database: String },
}

type R<T> = Result<T, String>;

// ---------------------------------------------------------------------------------------------
// Parser de valores
// ---------------------------------------------------------------------------------------------

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

impl Parser {
    fn new(text: &str) -> Self {
        Parser { chars: text.chars().collect(), pos: 0 }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_ws();
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> R<()> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(format!("Se esperaba «{c}» en la posición {}.", self.pos + 1))
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip_ws();
        self.pos >= self.chars.len()
    }

    fn ident(&mut self) -> Option<String> {
        self.skip_ws();
        let start = self.pos;
        if !self.peek().is_some_and(is_ident_start) {
            return None;
        }
        while self.peek().is_some_and(is_ident_char) {
            self.pos += 1;
        }
        Some(self.chars[start..self.pos].iter().collect())
    }

    /// Texto entre comillas simples o dobles, con las escapadas habituales.
    fn string(&mut self) -> R<String> {
        self.skip_ws();
        let quote = match self.peek() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(format!("Se esperaba un texto entre comillas en la posición {}.", self.pos + 1)),
        };
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err("Texto sin cerrar: falta la comilla de cierre.".to_string());
            };
            self.pos += 1;
            if c == quote {
                return Ok(out);
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            let Some(esc) = self.peek() else {
                return Err("Texto sin cerrar: falta la comilla de cierre.".to_string());
            };
            self.pos += 1;
            match esc {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                '0' => out.push('\0'),
                'u' => {
                    let hex: String = self.chars.iter().skip(self.pos).take(4).collect();
                    let code = u32::from_str_radix(&hex, 16)
                        .ok()
                        .filter(|_| hex.len() == 4)
                        .and_then(char::from_u32)
                        .ok_or_else(|| format!("Escapada \\u no válida en la posición {}.", self.pos))?;
                    out.push(code);
                    self.pos += 4;
                }
                other => out.push(other),
            }
        }
    }

    fn number(&mut self) -> R<Value> {
        self.skip_ws();
        let start = self.pos;
        if matches!(self.peek(), Some('-' | '+')) {
            self.pos += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E')) {
            let c = self.peek().unwrap_or(' ');
            self.pos += 1;
            if matches!(c, 'e' | 'E') && matches!(self.peek(), Some('-' | '+')) {
                self.pos += 1;
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let text = text.strip_prefix('+').unwrap_or(&text);
        if let Ok(n) = text.parse::<i64>() {
            return Ok(Value::Number(n.into()));
        }
        text.parse::<f64>()
            .ok()
            .and_then(Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| format!("Número no válido: {text}"))
    }

    /// `/patrón/opciones` → expresión regular BSON.
    fn regex(&mut self) -> R<Value> {
        self.skip_ws();
        self.pos += 1; // la barra de apertura
        let mut pattern = String::new();
        let mut in_class = false;
        loop {
            let Some(c) = self.peek() else {
                return Err("Expresión regular sin cerrar: falta la barra final.".to_string());
            };
            self.pos += 1;
            match c {
                '\\' => {
                    pattern.push(c);
                    if let Some(next) = self.peek() {
                        pattern.push(next);
                        self.pos += 1;
                    }
                }
                '[' => {
                    in_class = true;
                    pattern.push(c);
                }
                ']' => {
                    in_class = false;
                    pattern.push(c);
                }
                '/' if !in_class => break,
                _ => pattern.push(c),
            }
        }
        let mut options = String::new();
        while self.peek().is_some_and(|c| matches!(c, 'i' | 'm' | 's' | 'x' | 'u')) {
            options.push(self.peek().unwrap_or(' '));
            self.pos += 1;
        }
        Ok(json!({ "$regularExpression": { "pattern": pattern, "options": options } }))
    }

    fn value(&mut self, depth: usize) -> R<Value> {
        if depth > MAX_DEPTH {
            return Err("El valor está demasiado anidado.".to_string());
        }
        self.skip_ws();
        match self.peek() {
            Some('{') => self.object(depth),
            Some('[') => self.array(depth),
            Some('"' | '\'') => Ok(Value::String(self.string()?)),
            Some('/') => self.regex(),
            Some(c) if c.is_ascii_digit() || matches!(c, '-' | '+' | '.') => self.number(),
            Some(c) if is_ident_start(c) => self.word(depth),
            _ => Err(format!("Se esperaba un valor en la posición {}.", self.pos + 1)),
        }
    }

    fn object(&mut self, depth: usize) -> R<Value> {
        self.expect('{')?;
        let mut map = Map::new();
        loop {
            self.skip_ws();
            if self.eat('}') {
                break;
            }
            let key = match self.peek() {
                Some('"' | '\'') => self.string()?,
                Some(c) if is_ident_char(c) => {
                    let start = self.pos;
                    while self.peek().is_some_and(is_ident_char) {
                        self.pos += 1;
                    }
                    self.chars[start..self.pos].iter().collect()
                }
                _ => return Err(format!("Se esperaba el nombre de un campo en la posición {}.", self.pos + 1)),
            };
            self.expect(':')?;
            let value = self.value(depth + 1)?;
            map.insert(key, value);
            if !self.eat(',') {
                self.expect('}')?;
                break;
            }
        }
        Ok(Value::Object(map))
    }

    fn array(&mut self, depth: usize) -> R<Value> {
        self.expect('[')?;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.eat(']') {
                break;
            }
            items.push(self.value(depth + 1)?);
            if !self.eat(',') {
                self.expect(']')?;
                break;
            }
        }
        Ok(Value::Array(items))
    }

    /// Argumentos de una llamada: `(a, b, c)`. Devuelve `None` si no hay paréntesis.
    fn call_args(&mut self, depth: usize) -> R<Option<Vec<Value>>> {
        self.skip_ws();
        if self.peek() != Some('(') {
            return Ok(None);
        }
        self.pos += 1;
        let mut args = Vec::new();
        loop {
            self.skip_ws();
            if self.eat(')') {
                break;
            }
            args.push(self.value(depth + 1)?);
            if !self.eat(',') {
                self.expect(')')?;
                break;
            }
        }
        Ok(Some(args))
    }

    /// Palabras: `true`, `false`, `null` y los constructores de tipos BSON.
    fn word(&mut self, depth: usize) -> R<Value> {
        let mut name = self.ident().unwrap_or_default();
        if name == "new" {
            name = self.ident().ok_or_else(|| format!("Se esperaba un valor en la posición {}.", self.pos + 1))?;
        }
        match name.as_str() {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "null" | "undefined" => return Ok(Value::Null),
            _ => {}
        }
        let args = self.call_args(depth)?;
        let unsupported = || format!("Valor no admitido: {name}. El shell no ejecuta JavaScript.");
        let Some(args) = args else {
            return Err(unsupported());
        };
        match name.as_str() {
            "ObjectId" => match args.as_slice() {
                [Value::String(hex)] => Ok(json!({ "$oid": hex })),
                _ => Err("ObjectId() necesita el identificador como texto de 24 caracteres hexadecimales.".to_string()),
            },
            "ISODate" | "Date" => date_value(&name, &args),
            "NumberLong" | "Long" => match args.as_slice() {
                [Value::String(s)] => Ok(json!({ "$numberLong": s })),
                [Value::Number(n)] if n.is_i64() => Ok(json!({ "$numberLong": n.to_string() })),
                _ => Err(format!("{name}() necesita un número entero o un texto con el número.")),
            },
            "NumberInt" | "Int32" => match args.as_slice() {
                [Value::String(s)] => s
                    .trim()
                    .parse::<i32>()
                    .map(|n| json!(n))
                    .map_err(|_| format!("{name}() necesita un entero de 32 bits.")),
                [Value::Number(n)] => n
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .map(|v| json!(v))
                    .ok_or_else(|| format!("{name}() necesita un entero de 32 bits.")),
                _ => Err(format!("{name}() necesita un entero de 32 bits.")),
            },
            "NumberDecimal" | "Decimal128" => match args.as_slice() {
                [Value::String(s)] => Ok(json!({ "$numberDecimal": s })),
                [Value::Number(n)] => Ok(json!({ "$numberDecimal": n.to_string() })),
                _ => Err(format!("{name}() necesita el número como texto, por ejemplo {name}(\"1.5\").")),
            },
            "UUID" => match args.as_slice() {
                [Value::String(s)] => Ok(json!({ "$uuid": s })),
                _ => Err("UUID() necesita el identificador como texto.".to_string()),
            },
            _ => Err(unsupported()),
        }
    }
}

/// `ISODate("2026-03-01")`, `new Date("2026-03-01T10:00:00Z")` o `new Date(1700000000000)` → `{"$date": …}`.
fn date_value(name: &str, args: &[Value]) -> R<Value> {
    match args {
        [Value::String(s)] => {
            let s = s.trim();
            let date_only = s.len() == 10 && s.chars().filter(|c| *c == '-').count() == 2;
            let text = if date_only {
                format!("{s}T00:00:00Z")
            } else if s.contains('T') && !s.ends_with('Z') && !s.contains('+') && s.rfind('-').is_none_or(|i| i < 10) {
                format!("{s}Z")
            } else {
                s.to_string()
            };
            if mongodb::bson::DateTime::parse_rfc3339_str(&text).is_err() {
                return Err(format!("{name}() no reconoce la fecha «{s}». Usa un formato como 2026-03-01 o 2026-03-01T10:00:00Z."));
            }
            Ok(json!({ "$date": text }))
        }
        [Value::Number(n)] if n.is_i64() => Ok(json!({ "$date": { "$numberLong": n.to_string() } })),
        _ => Err(format!("{name}() necesita una fecha como texto, por ejemplo {name}(\"2026-03-01\").")),
    }
}

// ---------------------------------------------------------------------------------------------
// Parser de órdenes
// ---------------------------------------------------------------------------------------------

struct Seg {
    name: String,
    args: Option<Vec<Value>>,
    /// Escrito como `db["nombre"]`: siempre es el nombre de una colección.
    quoted: bool,
}

fn parse_chain(p: &mut Parser) -> R<Vec<Seg>> {
    let mut segs = Vec::new();
    loop {
        p.skip_ws();
        match p.peek() {
            Some('.') => {
                p.pos += 1;
                let name = p.ident().ok_or_else(|| format!("Se esperaba un nombre en la posición {}.", p.pos + 1))?;
                let args = p.call_args(0)?;
                segs.push(Seg { name, args, quoted: false });
            }
            Some('[') => {
                p.pos += 1;
                let name = p.string()?;
                p.expect(']')?;
                segs.push(Seg { name, args: None, quoted: true });
            }
            _ => return Ok(segs),
        }
    }
}

fn doc_arg(args: &[Value], index: usize, name: &str, what: &str) -> R<Document> {
    match args.get(index) {
        None => Ok(Document::new()),
        Some(v @ Value::Object(_)) => query::parse_document(&v.to_string(), what),
        Some(_) => Err(format!("El argumento {} de {name}() debe ser un objeto.", index + 1)),
    }
}

fn int_arg(args: &[Value], name: &str) -> R<i64> {
    match args {
        [Value::Number(n)] => n.as_i64().ok_or_else(|| format!("El argumento de {name}() debe ser un número entero.")),
        _ => Err(format!("{name}() necesita un solo argumento: un número entero.")),
    }
}

/// Argumento de `.explain()`: ninguno (`queryPlanner`) o el nivel de detalle como texto.
fn explain_arg(args: &[Value]) -> R<String> {
    match args {
        [] => Ok("queryPlanner".to_string()),
        [Value::String(level)] => {
            explain::check_verbosity(level)?;
            Ok(level.clone())
        }
        _ => Err("explain() acepta como máximo el nivel de detalle, escrito como texto.".to_string()),
    }
}

fn max_args(args: &[Value], max: usize, name: &str) -> R<()> {
    if args.len() > max {
        return Err(format!("{name}() acepta como máximo {max} argumentos."));
    }
    Ok(())
}

fn interpret(segs: &[Seg]) -> R<Command> {
    let first = segs
        .first()
        .ok_or_else(|| "Falta la operación, por ejemplo db.coleccion.find().".to_string())?;
    let (collection, rest): (String, &[Seg]) = match (&first.args, first.quoted) {
        (None, _) | (_, true) => (first.name.clone(), &segs[1..]),
        (Some(args), false) => match first.name.as_str() {
            "getName" | "getCollectionNames" => {
                if !args.is_empty() || segs.len() > 1 {
                    return Err(format!("db.{}() no admite argumentos ni más llamadas encadenadas.", first.name));
                }
                return Ok(if first.name == "getName" { Command::CurrentDb } else { Command::CollectionNames });
            }
            "getCollection" => match args.as_slice() {
                [Value::String(name)] => (name.clone(), &segs[1..]),
                _ => return Err("db.getCollection() necesita el nombre de la colección como texto.".to_string()),
            },
            other => return Err(format!("db.{other}() no está disponible en el shell de solo lectura.")),
        },
    };
    query::validate_collection(&collection)?;

    let op = rest
        .first()
        .ok_or_else(|| format!("Falta la operación, por ejemplo db.{collection}.find()."))?;
    let args = op
        .args
        .as_deref()
        .ok_or_else(|| format!("{} necesita paréntesis, por ejemplo {}().", op.name, op.name))?;
    let chain = &rest[1..];
    let name = op.name.as_str();

    let no_chain = |chain: &[Seg]| -> R<()> {
        match chain.iter().find(|s| s.name != "toArray") {
            Some(extra) => Err(format!("Después de {name}() no se puede encadenar {}().", extra.name)),
            None => Ok(()),
        }
    };

    match name {
        "find" | "findOne" => {
            max_args(args, 2, name)?;
            let mut cmd = FindCmd {
                collection: collection.clone(),
                filter: doc_arg(args, 0, name, "El filtro")?,
                projection: doc_arg(args, 1, name, "La proyección")?,
                sort: Document::new(),
                skip: 0,
                limit: None,
                one: name == "findOne",
                explain: None,
            };
            if cmd.one {
                no_chain(chain)?;
                return Ok(Command::Find(cmd));
            }
            for (i, seg) in chain.iter().enumerate() {
                let a = seg.args.as_deref().unwrap_or(&[]);
                match seg.name.as_str() {
                    "sort" => {
                        cmd.sort = match a {
                            [Value::Object(_)] => doc_arg(a, 0, "sort", "El orden")?,
                            _ => return Err("sort() necesita un objeto, por ejemplo sort({ campo: 1 }).".to_string()),
                        }
                    }
                    "limit" => {
                        let n = int_arg(a, "limit")?;
                        if !(1..=query::MAX_LIMIT).contains(&n) {
                            return Err(format!("limit() debe estar entre 1 y {}.", query::MAX_LIMIT));
                        }
                        cmd.limit = Some(n);
                    }
                    "skip" => {
                        let n = int_arg(a, "skip")?;
                        if n < 0 || n as u64 > query::MAX_SKIP {
                            return Err(format!("skip() debe estar entre 0 y {}.", query::MAX_SKIP));
                        }
                        cmd.skip = n as u64;
                    }
                    "explain" if i + 1 == chain.len() => cmd.explain = Some(explain_arg(a)?),
                    "toArray" | "pretty" => {}
                    "count" if i + 1 == chain.len() => return Ok(Command::Count { collection, filter: cmd.filter }),
                    other => return Err(format!("Después de find() no se puede encadenar {other}().")),
                }
            }
            Ok(Command::Find(cmd))
        }
        "aggregate" => {
            let mut explain = None;
            for (i, seg) in chain.iter().enumerate() {
                match seg.name.as_str() {
                    "toArray" => {}
                    "explain" if i + 1 == chain.len() => explain = Some(explain_arg(seg.args.as_deref().unwrap_or(&[]))?),
                    other => return Err(format!("Después de aggregate() no se puede encadenar {other}().")),
                }
            }
            match args {
                [array @ Value::Array(_)] => Ok(Command::Aggregate {
                    collection,
                    pipeline: query::parse_pipeline(&array.to_string())?,
                    explain,
                }),
                _ => Err("aggregate() necesita un solo argumento: un arreglo de etapas entre corchetes.".to_string()),
            }
        }
        "countDocuments" | "count" => {
            no_chain(chain)?;
            max_args(args, 1, name)?;
            Ok(Command::Count { collection, filter: doc_arg(args, 0, name, "El filtro")? })
        }
        "estimatedDocumentCount" => {
            no_chain(chain)?;
            max_args(args, 0, name)?;
            Ok(Command::EstimatedCount { collection })
        }
        "distinct" => {
            no_chain(chain)?;
            max_args(args, 2, name)?;
            let field = match args.first() {
                Some(Value::String(f)) if !f.is_empty() => f.clone(),
                _ => return Err("distinct() necesita el nombre del campo como texto.".to_string()),
            };
            Ok(Command::Distinct { collection, field, filter: doc_arg(args, 1, name, "El filtro")? })
        }
        w if WRITE_METHODS.contains(&w) => {
            Err(format!("El shell de Hyrax es de solo lectura: {w}() escribe datos."))
        }
        other => Err(format!(
            "El método {other}() no está disponible. Admite find, findOne, aggregate, countDocuments, estimatedDocumentCount y distinct."
        )),
    }
}

/// Analiza una orden del shell. No toca la red: los errores de sintaxis y de seguridad salen antes de ejecutar.
pub fn parse(input: &str) -> R<Command> {
    if input.len() > MAX_INPUT {
        return Err("El comando es demasiado largo.".to_string());
    }
    let text = input.trim().trim_end_matches(';').trim();
    if text.is_empty() {
        return Err("Escribe un comando, por ejemplo db.coleccion.find().".to_string());
    }
    let mut words = text.split_whitespace();
    match words.next() {
        Some("show") => {
            return match (words.next(), words.next()) {
                (Some("dbs" | "databases"), None) => Ok(Command::ShowDatabases),
                (Some("collections" | "tables"), None) => Ok(Command::ShowCollections),
                _ => Err("Solo se admiten show dbs y show collections.".to_string()),
            };
        }
        Some("use") => {
            let rest = text["use".len()..].trim();
            let name = rest.trim_matches(|c| c == '"' || c == '\'');
            if name.is_empty() || name.contains(char::is_whitespace) {
                return Err("use necesita el nombre de la base de datos, por ejemplo use mibase.".to_string());
            }
            query::validate_database(name)?;
            return Ok(Command::Use(name.to_string()));
        }
        _ => {}
    }

    let mut p = Parser::new(text);
    if p.ident().as_deref() != Some("db") {
        return Err("El comando debe empezar por db, por ejemplo db.coleccion.find().".to_string());
    }
    if p.at_end() {
        return Ok(Command::CurrentDb);
    }
    let segs = parse_chain(&mut p)?;
    if !p.at_end() {
        return Err(format!("Sobra texto después del comando, desde la posición {}.", p.pos + 1));
    }
    interpret(&segs)
}

// ---------------------------------------------------------------------------------------------
// Ejecución
// ---------------------------------------------------------------------------------------------

fn canonical(value: Bson) -> String {
    value.into_canonical_extjson().to_string()
}

fn format_size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut n = bytes as f64;
    let mut u = 0;
    while n >= 1024.0 && u < units.len() - 1 {
        n /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{n:.1} {}", units[u])
    }
}

/// Ejecuta una orden ya analizada. `database` es la base actual del shell.
pub async fn run(session: &MongoSession, database: &str, command: Command) -> R<ShellOutput> {
    let client = &session.client;
    let timeout = query::effective_timeout(0, session.production);
    let started = Instant::now();
    let elapsed = || started.elapsed().as_millis() as u64;

    match command {
        Command::Use(name) => Ok(ShellOutput::Use { database: name }),
        Command::CurrentDb => Ok(ShellOutput::Text { lines: vec![database.to_string()] }),
        Command::ShowDatabases => {
            let list = browse::list_databases(client, &session.default_db).await?;
            let width = list.iter().map(|d| d.name.chars().count()).max().unwrap_or(0);
            let lines = list
                .iter()
                .map(|d| {
                    let size = d.size_on_disk.map(format_size).unwrap_or_default();
                    format!("{:<width$}  {size}", d.name).trim_end().to_string()
                })
                .collect();
            Ok(ShellOutput::Text { lines })
        }
        Command::ShowCollections => {
            query::validate_database(database)?;
            let list = browse::list_collections(client, database).await?;
            Ok(ShellOutput::Text { lines: list.into_iter().map(|c| c.name).collect() })
        }
        Command::CollectionNames => {
            query::validate_database(database)?;
            let list = browse::list_collections(client, database).await?;
            let names: Vec<Bson> = list.into_iter().map(|c| Bson::String(c.name)).collect();
            Ok(ShellOutput::Value { json: canonical(Bson::Array(names)), truncated: false, elapsed_ms: elapsed() })
        }
        Command::Find(FindCmd { explain: Some(level), collection, filter, projection, sort, skip, limit, .. }) => {
            let json = explain::explain_find(client, database, &collection, filter, sort, projection, skip, limit, timeout, &level)
                .await?;
            Ok(ShellOutput::Value { json, truncated: false, elapsed_ms: elapsed() })
        }
        Command::Find(cmd) => {
            let batch = if cmd.one { 1 } else { cmd.limit.unwrap_or(DEFAULT_BATCH) };
            let params = browse::FindParams {
                filter: cmd.filter,
                sort: cmd.sort,
                projection: cmd.projection,
                skip: cmd.skip,
                // uno más, para saber si quedan documentos sin mostrar
                limit: batch + 1,
                timeout,
            };
            let mut page = browse::find(client, database, &cmd.collection, params).await?;
            let has_more = !cmd.one && page.documents.len() as i64 > batch;
            page.documents.truncate(batch as usize);
            if cmd.one && page.documents.is_empty() {
                return Ok(ShellOutput::Value { json: "null".to_string(), truncated: false, elapsed_ms: page.elapsed_ms });
            }
            Ok(ShellOutput::Documents {
                documents: page.documents,
                has_more,
                truncated: page.truncated,
                elapsed_ms: page.elapsed_ms,
            })
        }
        Command::Aggregate { collection, pipeline, explain: Some(level) } => {
            let json = explain::explain_aggregate(client, database, &collection, pipeline, timeout, &level).await?;
            Ok(ShellOutput::Value { json, truncated: false, elapsed_ms: elapsed() })
        }
        Command::Aggregate { collection, pipeline, explain: None } => {
            let mut page = browse::aggregate(client, database, &collection, pipeline, DEFAULT_BATCH + 1, timeout).await?;
            let has_more = page.documents.len() as i64 > DEFAULT_BATCH;
            page.documents.truncate(DEFAULT_BATCH as usize);
            Ok(ShellOutput::Documents {
                documents: page.documents,
                has_more,
                truncated: page.truncated && !has_more,
                elapsed_ms: page.elapsed_ms,
            })
        }
        Command::Count { collection, filter } => {
            let n = browse::count(client, database, &collection, filter, timeout).await?;
            Ok(ShellOutput::Value { json: n.to_string(), truncated: false, elapsed_ms: elapsed() })
        }
        Command::EstimatedCount { collection } => {
            let n = browse::estimated_count(client, database, &collection).await?;
            Ok(ShellOutput::Value { json: n.to_string(), truncated: false, elapsed_ms: elapsed() })
        }
        Command::Distinct { collection, field, filter } => {
            query::validate_database(database)?;
            query::validate_collection(&collection)?;
            let mut values = client
                .database(database)
                .collection::<Document>(&collection)
                .distinct(field, filter)
                .max_time(timeout)
                .await
                .map_err(|e| format!("MongoDB: {e}"))?;
            let truncated = values.len() > MAX_DISTINCT;
            values.truncate(MAX_DISTINCT);
            Ok(ShellOutput::Value { json: canonical(Bson::Array(values)), truncated, elapsed_ms: elapsed() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId};

    fn find(input: &str) -> FindCmd {
        match parse(input).unwrap() {
            Command::Find(f) => f,
            other => panic!("se esperaba find, salió {other:?}"),
        }
    }

    #[test]
    fn show_use_and_db() {
        assert_eq!(parse("show dbs").unwrap(), Command::ShowDatabases);
        assert_eq!(parse("show databases;").unwrap(), Command::ShowDatabases);
        assert_eq!(parse("show collections").unwrap(), Command::ShowCollections);
        assert_eq!(parse("use shop").unwrap(), Command::Use("shop".into()));
        assert_eq!(parse("use 'shop'").unwrap(), Command::Use("shop".into()));
        assert_eq!(parse("db").unwrap(), Command::CurrentDb);
        assert_eq!(parse("db.getName()").unwrap(), Command::CurrentDb);
        assert_eq!(parse("db.getCollectionNames()").unwrap(), Command::CollectionNames);
        assert!(parse("use").is_err());
        assert!(parse("use a b").is_err());
        assert!(parse("use a.b").is_err());
        assert!(parse("show users").is_err());
    }

    #[test]
    fn find_with_filter_projection_and_chain() {
        let f = find(r#"db.users.find({ status: "OPEN", age: { $gt: 30 } }, { name: 1, _id: 0 }).sort({ age: -1 }).skip(5).limit(10)"#);
        assert_eq!(f.collection, "users");
        assert_eq!(f.filter, doc! { "status": "OPEN", "age": { "$gt": 30 } });
        assert_eq!(f.projection, doc! { "name": 1, "_id": 0 });
        assert_eq!(f.sort, doc! { "age": -1 });
        assert_eq!(f.skip, 5);
        assert_eq!(f.limit, Some(10));
        assert!(!f.one);
        let all = find("db.users.find()");
        assert!(all.filter.is_empty());
        assert_eq!(all.limit, None);
        assert!(find("db.users.findOne({ a: 1 })").one);
        assert_eq!(find("db.users.find({}).toArray()").collection, "users");
        assert_eq!(find("db.users.find().pretty();").collection, "users");
    }

    #[test]
    fn collection_by_name_with_getcollection_and_brackets() {
        assert_eq!(find(r#"db.getCollection("order-items").find()"#).collection, "order-items");
        assert_eq!(find(r#"db["system.views"].find()"#).collection, "system.views");
        assert_eq!(find("db.a_b.find()").collection, "a_b");
    }

    #[test]
    fn mongosh_literals_become_bson_types() {
        let f = find(
            r#"db.t.find({ _id: ObjectId("507f1f77bcf86cd799439011"), at: { $gte: ISODate("2026-03-01") },
               n: NumberLong("9007199254740993"), i: NumberInt(5), d: NumberDecimal("1.50"),
               name: /^an/i, ok: true, none: null, 'single': 'quo\'te', trailing: [1, 2, 3,], },)"#,
        );
        assert_eq!(f.filter.get_object_id("_id").unwrap(), ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap());
        let at = f.filter.get_document("at").unwrap().get_datetime("$gte").unwrap();
        assert_eq!(at.timestamp_millis(), 1_772_323_200_000);
        assert_eq!(f.filter.get_i64("n").unwrap(), 9_007_199_254_740_993);
        assert_eq!(f.filter.get_i32("i").unwrap(), 5);
        assert!(matches!(f.filter.get("d"), Some(Bson::Decimal128(_))));
        assert!(matches!(f.filter.get("name"), Some(Bson::RegularExpression(r)) if &*r.pattern == "^an" && &*r.options == "i"));
        assert!(f.filter.get_bool("ok").unwrap());
        assert!(matches!(f.filter.get("none"), Some(Bson::Null)));
        assert_eq!(f.filter.get_str("single").unwrap(), "quo'te");
        assert_eq!(f.filter.get_array("trailing").unwrap().len(), 3);
    }

    #[test]
    fn dates_accept_common_forms() {
        let ms = |s: &str| {
            let f = find(&format!(r#"db.t.find({{ at: new Date("{s}") }})"#));
            f.filter.get_datetime("at").unwrap().timestamp_millis()
        };
        assert_eq!(ms("2026-03-01"), 1_772_323_200_000);
        assert_eq!(ms("2026-03-01T00:00:00Z"), 1_772_323_200_000);
        assert_eq!(ms("2026-03-01T00:00:00"), 1_772_323_200_000);
        let n = find("db.t.find({ at: new Date(1772323200000) })");
        assert_eq!(n.filter.get_datetime("at").unwrap().timestamp_millis(), 1_772_323_200_000);
        assert!(parse(r#"db.t.find({ at: ISODate("ayer") })"#).is_err());
        assert!(parse("db.t.find({ at: ISODate() })").is_err());
    }

    #[test]
    fn aggregate_counts_and_distinct() {
        match parse(r#"db.t.aggregate([{ $match: { a: 1 } }, { $group: { _id: "$b", n: { $sum: 1 } } }])"#).unwrap() {
            Command::Aggregate { collection, pipeline, .. } => {
                assert_eq!(collection, "t");
                assert_eq!(pipeline.len(), 2);
                assert!(pipeline[0].contains_key("$match"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            parse("db.t.countDocuments({ a: 1 })").unwrap(),
            Command::Count { collection: "t".into(), filter: doc! { "a": 1 } }
        );
        assert_eq!(
            parse("db.t.find({ a: 1 }).count()").unwrap(),
            Command::Count { collection: "t".into(), filter: doc! { "a": 1 } }
        );
        assert_eq!(parse("db.t.estimatedDocumentCount()").unwrap(), Command::EstimatedCount { collection: "t".into() });
        assert_eq!(
            parse(r#"db.t.distinct("city", { active: true })"#).unwrap(),
            Command::Distinct { collection: "t".into(), field: "city".into(), filter: doc! { "active": true } }
        );
    }

    #[test]
    fn writes_javascript_and_dangerous_operators_are_rejected() {
        let rejected = [
            r#"db.t.insertOne({ a: 1 })"#,
            r#"db.t.deleteMany({})"#,
            r#"db.t.drop()"#,
            r#"db.dropDatabase()"#,
            r#"db.runCommand({ ping: 1 })"#,
            r#"db.t.find({ $where: "sleep(1000)" })"#,
            r#"db.t.find({ a: { $function: { body: "x", args: [], lang: "js" } } })"#,
            r#"db.t.aggregate([{ $out: "x" }])"#,
            r#"db.t.aggregate([{ $merge: { into: "x" } }])"#,
            r#"db.t.aggregate([{ $match: { $expr: { $function: { body: "x", args: [], lang: "js" } } } }])"#,
            r#"db.t.find({ a: function() { return 1 } })"#,
            r#"db.t.find({ a: (() => 1)() })"#,
            r#"db.t.find({ a: Math.random() })"#,
            r#"db.t.find({ a: eval("1") })"#,
            r#"db.t.find({ a: process })"#,
            r#"db.t.find().forEach(printjson)"#,
            r#"db.t.find().map(x => x)"#,
            r#"sleep(1000)"#,
            r#"var x = 1"#,
            r#"print("hola")"#,
            r#"db.t.find(); db.t.drop()"#,
        ];
        for text in rejected {
            assert!(parse(text).is_err(), "debía rechazarse: {text}");
        }
    }

    #[test]
    fn syntax_errors_and_limits() {
        for text in [
            "",
            "   ",
            "db.t.find(",
            "db.t.find({ a: })",
            "db.t.find({ a: 1 }",
            "db.t.find({ a: 'sin cerrar })",
            "db.t.find()).",
            "db.t",
            "db.t.find",
            "db.t.find().limit(0)",
            "db.t.find().limit(201)",
            "db.t.find().limit('x')",
            "db.t.find().skip(-1)",
            "db.t.find().sort(1)",
            "db.t.find(1)",
            "db.t.find({}, {}, {})",
            "db.t.aggregate({})",
            "db.t.aggregate([])",
            "db.t.aggregate([{ a: 1 }])",
            "db.t.findOne().limit(1)",
            "db.t.find().count().limit(1)",
            "db.t$x.find()",
            "users.find()",
            "db..find()",
        ] {
            assert!(parse(text).is_err(), "debía fallar: {text:?}");
        }
        let deep = format!("db.t.find({}1{})", "[".repeat(200), "]".repeat(200));
        assert!(parse(&deep).is_err());
        assert!(parse(&format!("db.t.find({{ a: \"{}\" }})", "x".repeat(MAX_INPUT))).is_err());
    }

    #[test]
    fn explain_is_a_terminal_step_with_an_optional_level() {
        assert_eq!(find("db.t.find({ a: 1 }).explain()").explain.as_deref(), Some("queryPlanner"));
        assert_eq!(find(r#"db.t.find().sort({ a: 1 }).explain("executionStats")"#).explain.as_deref(), Some("executionStats"));
        assert!(find("db.t.find()").explain.is_none());
        match parse(r#"db.t.aggregate([{ $match: {} }]).explain("allPlansExecution")"#).unwrap() {
            Command::Aggregate { explain, .. } => assert_eq!(explain.as_deref(), Some("allPlansExecution")),
            other => panic!("{other:?}"),
        }
        for bad in [
            r#"db.t.find().explain("todo")"#,
            "db.t.find().explain(1)",
            "db.t.find().explain().limit(1)",
            "db.t.findOne().explain()",
            "db.t.aggregate([{ $match: {} }]).explain().toArray()",
            "db.t.countDocuments().explain()",
        ] {
            assert!(parse(bad).is_err(), "debía rechazarse: {bad}");
        }
    }

    #[test]
    fn find_sort_keeps_field_order() {
        let f = find("db.t.find().sort({ b: -1, a: 1, c: 1 })");
        assert_eq!(f.sort.keys().collect::<Vec<_>>(), ["b", "a", "c"]);
    }

    async fn run_text(session: &MongoSession, db: &str, input: &str) -> ShellOutput {
        run(session, db, parse(input).unwrap()).await.unwrap()
    }

    /// Necesita un `mongod` DESECHABLE (`HYRAX_MONGO_TEST_HOST` y `HYRAX_MONGO_TEST_PORT`). Crea y borra la base
    /// `hyrax_shell_test`; nunca toca otra.
    #[tokio::test]
    #[ignore = "necesita un mongod desechable"]
    async fn runs_shell_commands_against_a_real_server() {
        const DB: &str = "hyrax_shell_test";
        let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("falta {n}"));
        let mut profile: crate::models::ConnectionProfile = serde_json::from_str(
            r#"{"id":"m","name":"m","host":"localhost","port":27017,"database":"","user":"","engine":"mongodb"}"#,
        )
        .unwrap();
        profile.host = var("HYRAX_MONGO_TEST_HOST");
        profile.port = var("HYRAX_MONGO_TEST_PORT").parse().unwrap();
        let client = crate::mongo::connect(&profile).await.unwrap();
        let session = MongoSession { client: client.clone(), production: false, default_db: String::new() };
        let db = client.database(DB);
        db.drop().await.unwrap();
        let people = db.collection::<Document>("people");
        let mut docs: Vec<Document> = (0..60).map(|i| doc! { "n": i, "city": if i % 2 == 0 { "Lima" } else { "Cusco" } }).collect();
        docs.push(doc! { "n": 100, "name": "Ana", "born": mongodb::bson::DateTime::parse_rfc3339_str("1996-03-01T00:00:00Z").unwrap() });
        people.insert_many(docs).await.unwrap();

        // show dbs / show collections / getCollectionNames / use / db
        match run_text(&session, DB, "show dbs").await {
            ShellOutput::Text { lines } => assert!(lines.iter().any(|l| l.starts_with(DB))),
            other => panic!("{other:?}"),
        }
        match run_text(&session, DB, "show collections").await {
            ShellOutput::Text { lines } => assert_eq!(lines, vec!["people"]),
            other => panic!("{other:?}"),
        }
        match run_text(&session, DB, "db.getCollectionNames()").await {
            ShellOutput::Value { json, .. } => assert_eq!(json, r#"["people"]"#),
            other => panic!("{other:?}"),
        }
        assert!(matches!(run_text(&session, DB, "use otra").await, ShellOutput::Use { database } if database == "otra"));
        assert!(matches!(run_text(&session, DB, "db").await, ShellOutput::Text { lines } if lines == vec![DB]));

        // find: el lote por omisión (50) avisa de que hay más; limit y skip se respetan
        match run_text(&session, DB, "db.people.find()").await {
            ShellOutput::Documents { documents, has_more, .. } => {
                assert_eq!(documents.len(), 50);
                assert!(has_more);
            }
            other => panic!("{other:?}"),
        }
        match run_text(&session, DB, "db.people.find({ city: 'Lima' }, { n: 1, _id: 0 }).sort({ n: -1 }).skip(1).limit(3)").await {
            ShellOutput::Documents { documents, has_more, .. } => {
                assert_eq!(documents.len(), 3);
                assert!(has_more);
                let first: serde_json::Value = serde_json::from_str(&documents[0]).unwrap();
                assert_eq!(first["n"]["$numberInt"], "56"); // 58 es el mayor par; skip(1) salta ese
                assert_eq!(first.as_object().unwrap().len(), 1);
            }
            other => panic!("{other:?}"),
        }
        // fechas y findOne
        match run_text(&session, DB, r#"db.people.findOne({ born: { $lt: ISODate("2000-01-01") } })"#).await {
            ShellOutput::Documents { documents, has_more, .. } => {
                assert_eq!(documents.len(), 1);
                assert!(!has_more);
                assert!(documents[0].contains("Ana"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            run_text(&session, DB, r#"db.people.findOne({ name: "nadie" })"#).await,
            ShellOutput::Value { json, .. } if json == "null"
        ));

        // conteos y distinct
        assert!(matches!(run_text(&session, DB, "db.people.countDocuments({ city: 'Cusco' })").await, ShellOutput::Value { json, .. } if json == "30"));
        assert!(matches!(run_text(&session, DB, "db.people.find({ city: 'Lima' }).count()").await, ShellOutput::Value { json, .. } if json == "30"));
        assert!(matches!(run_text(&session, DB, "db.people.estimatedDocumentCount()").await, ShellOutput::Value { json, .. } if json == "61"));
        match run_text(&session, DB, r#"db.people.distinct("city")"#).await {
            ShellOutput::Value { json, truncated, .. } => {
                assert!(!truncated);
                let mut values: Vec<String> = serde_json::from_str::<Vec<String>>(&json).unwrap();
                values.sort();
                assert_eq!(values, vec!["Cusco", "Lima"]);
            }
            other => panic!("{other:?}"),
        }

        // aggregate
        match run_text(&session, DB, r#"db.people.aggregate([{ $match: { city: { $exists: true } } }, { $group: { _id: "$city", total: { $sum: 1 } } }, { $sort: { _id: 1 } }])"#).await {
            ShellOutput::Documents { documents, .. } => {
                assert_eq!(documents.len(), 2);
                assert!(documents[0].contains("Cusco") && documents[0].contains("30"));
            }
            other => panic!("{other:?}"),
        }

        // un error del servidor llega como mensaje, y nada se escribió
        assert!(run(&session, DB, parse("db.people.find({ n: { $bogus: 1 } })").unwrap()).await.unwrap_err().contains("MongoDB"));
        assert_eq!(people.count_documents(doc! {}).await.unwrap(), 61);

        db.drop().await.unwrap();
    }

    #[test]
    fn canonical_output_keeps_types() {
        let text = canonical(Bson::Array(vec![Bson::Int32(1), Bson::String("a".into())]));
        assert_eq!(text, r#"[{"$numberInt":"1"},"a"]"#);
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
    }
}
