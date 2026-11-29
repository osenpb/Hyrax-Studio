// Edición a través de vistas actualizables. Una vista no tiene clave primaria, pero si PostgreSQL la considera
// actualizable de forma automática (una sola tabla base, sin agrupar ni unir) y expone todas las columnas de la clave
// primaria de esa tabla, esas columnas de la vista identifican cada fila igual que lo haría la clave.
//
// La correspondencia columna de la vista → columna de la tabla base se saca de la definición normalizada
// (`pg_get_viewdef`): la columna n de la vista es el elemento n de la lista del SELECT.

use tokio_postgres::Client;

use crate::db;

/// Recorre `text` y devuelve las posiciones (en bytes) donde empieza cada trozo al partir por `sep` fuera de
/// paréntesis, comillas dobles (identificadores) y simples (cadenas).
fn top_level_cuts(text: &str, sep: char) -> Vec<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut cuts = Vec::new();
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            c if c == sep && depth == 0 => cuts.push(i),
            _ => {}
        }
    }
    cuts
}

/// Posición de la palabra `keyword` (sin distinguir mayúsculas) fuera de paréntesis y comillas.
fn find_top_level_word(text: &str, keyword: &str) -> Option<usize> {
    let lower = text.to_lowercase();
    // `to_lowercase` puede cambiar la longitud con letras raras; si pasa, no se intenta
    if lower.len() != text.len() {
        return None;
    }
    let depth_ok = |i: usize| -> bool {
        // la palabra debe estar a profundidad 0: se mira que el prefijo tenga los paréntesis y comillas cerrados
        let prefix = &text[..i];
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        for c in prefix.chars() {
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '"' | '\'' => quote = Some(c),
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                _ => {}
            }
        }
        depth == 0 && quote.is_none()
    };
    let mut from = 0;
    while let Some(found) = lower[from..].find(keyword) {
        let i = from + found;
        let before_ok = i == 0 || !lower.as_bytes()[i - 1].is_ascii_alphanumeric() && lower.as_bytes()[i - 1] != b'_';
        let after = i + keyword.len();
        let after_ok = after >= lower.len() || !lower.as_bytes()[after].is_ascii_alphanumeric() && lower.as_bytes()[after] != b'_';
        if before_ok && after_ok && depth_ok(i) {
            return Some(i);
        }
        from = i + keyword.len();
    }
    None
}

fn unquote(ident: &str) -> String {
    match ident.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => ident.to_string(),
    }
}

/// Si `expr` es una referencia simple a una columna (`col`, `t.col`, `"Col"`, `t."Col"`), el nombre de la columna.
fn simple_column(expr: &str) -> Option<String> {
    let expr = expr.trim();
    let ident = |s: &str| -> bool {
        if s.starts_with('"') {
            s.len() >= 2 && s.ends_with('"') && !s[1..s.len() - 1].replace("\"\"", "").contains('"')
        } else {
            !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
        }
    };
    let parts = {
        let cuts = top_level_cuts(expr, '.');
        match cuts.as_slice() {
            [] => vec![expr],
            [i] => vec![&expr[..*i], &expr[i + 1..]],
            _ => return None,
        }
    };
    if !parts.iter().all(|p| ident(p)) {
        return None;
    }
    Some(unquote(parts.last()?))
}

/// Columna de la tabla base de cada columna de salida de la vista (`None` si es una expresión), o `None` si la
/// definición no tiene la forma simple esperada.
pub fn base_columns(viewdef: &str) -> Option<Vec<Option<String>>> {
    let def = viewdef.trim().trim_end_matches(';').trim();
    let lower = def.to_lowercase();
    if lower.len() != def.len() || !lower.starts_with("select") {
        return None;
    }
    let body = &def["select".len()..];
    let from = find_top_level_word(body, "from")?;
    let list = body[..from].trim();
    // DISTINCT, ALL y similares cambian el significado de la lista
    let first = list.split_whitespace().next().unwrap_or("").to_lowercase();
    if first == "distinct" || first == "all" {
        return None;
    }
    let mut items = Vec::new();
    let mut start = 0;
    for cut in top_level_cuts(list, ',') {
        items.push(&list[start..cut]);
        start = cut + 1;
    }
    items.push(&list[start..]);
    Some(
        items
            .iter()
            .map(|item| {
                let item = item.trim();
                let expr = match find_last_as(item) {
                    Some(i) => &item[..i],
                    None => item,
                };
                simple_column(expr)
            })
            .collect(),
    )
}

/// Posición del último ` AS ` de un elemento de la lista, fuera de paréntesis y comillas.
fn find_last_as(item: &str) -> Option<usize> {
    let lower = item.to_lowercase();
    if lower.len() != item.len() {
        return None;
    }
    let mut last = None;
    let mut from = 0;
    while let Some(found) = lower[from..].find(" as ") {
        let i = from + found;
        let prefix = &item[..i];
        let balanced = {
            let mut depth = 0i32;
            let mut quote: Option<char> = None;
            for c in prefix.chars() {
                if let Some(q) = quote {
                    if c == q {
                        quote = None;
                    }
                    continue;
                }
                match c {
                    '"' | '\'' => quote = Some(c),
                    '(' | '[' => depth += 1,
                    ')' | ']' => depth -= 1,
                    _ => {}
                }
            }
            depth == 0 && quote.is_none()
        };
        if balanced {
            last = Some(i);
        }
        from = i + 4;
    }
    last
}

/// Columnas de la vista que forman la clave de su tabla base, en el orden de la clave. `None` si la vista no es
/// actualizable de forma automática, no tiene una única tabla base con clave primaria o no la expone entera.
pub fn key_columns(base: &[Option<String>], view_columns: &[String], base_pk: &[String]) -> Option<Vec<String>> {
    if base.len() != view_columns.len() || base_pk.is_empty() {
        return None;
    }
    base_pk
        .iter()
        .map(|pk| base.iter().position(|b| b.as_deref() == Some(pk.as_str())).map(|i| view_columns[i].clone()))
        .collect()
}

/// Columnas de una vista que sirven de clave para editarla. `Ok(None)` si no es una vista editable.
pub async fn resolve(client: &Client, schema: &str, view: &str) -> Result<Option<Vec<String>>, String> {
    let rows = client
        .query(
            "SELECT c.oid, c.relkind::text, pg_relation_is_updatable(c.oid, false) FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2",
            &[&schema, &view],
        )
        .await
        .map_err(db::err)?;
    let Some(row) = rows.first() else { return Ok(None) };
    let oid: u32 = row.get(0);
    let kind: String = row.get(1);
    let events: i32 = row.get(2);
    // 4 = UPDATE: sin él no hay edición posible
    if kind != "v" || events & 4 == 0 {
        return Ok(None);
    }
    let bases = client
        .query(
            "SELECT DISTINCT d.refobjid::oid, b.relkind::text FROM pg_depend d \
             JOIN pg_rewrite r ON r.oid = d.objid AND d.classid = 'pg_rewrite'::regclass \
             JOIN pg_class b ON b.oid = d.refobjid \
             WHERE r.ev_class = $1 AND d.refclassid = 'pg_class'::regclass AND d.refobjid <> $1",
            &[&oid],
        )
        .await
        .map_err(db::err)?;
    let [base] = bases.as_slice() else { return Ok(None) };
    let base_oid: u32 = base.get(0);
    let base_kind: String = base.get(1);
    if base_kind != "r" && base_kind != "p" {
        return Ok(None);
    }
    let pk: Vec<String> = client
        .query(
            "SELECT a.attname::text FROM pg_index i \
             JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey) \
             WHERE i.indrelid = $1 AND i.indisprimary ORDER BY array_position(i.indkey::int2[], a.attnum)",
            &[&base_oid],
        )
        .await
        .map_err(db::err)?
        .iter()
        .map(|r| r.get(0))
        .collect();
    let viewdef: String = client
        .query_one("SELECT pg_get_viewdef($1::oid, false)", &[&oid])
        .await
        .map_err(db::err)?
        .get(0);
    let Some(mapping) = base_columns(&viewdef) else { return Ok(None) };
    let view_columns: Vec<String> = db::list_columns(client, schema, view).await?.into_iter().map(|c| c.name).collect();
    Ok(key_columns(&mapping, &view_columns, &pk))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_base_column_of_each_output_column() {
        let def = " SELECT o.id,\n    o.total AS amount,\n    (o.price * 2::numeric) AS double_price,\n    \"Name\",\n    o.\"Full Name\" AS full\n   FROM orders o\n  WHERE (o.active);";
        assert_eq!(
            base_columns(def).unwrap(),
            vec![
                Some("id".into()),
                Some("total".into()),
                None,
                Some("Name".into()),
                Some("Full Name".into())
            ]
        );
    }

    #[test]
    fn ignores_commas_and_from_inside_expressions_and_strings() {
        let def = "SELECT t.a, concat(t.b, ', from') AS c, (SELECT 1 FROM x) AS d, t.e FROM tabla t";
        assert_eq!(
            base_columns(def).unwrap(),
            vec![Some("a".into()), None, None, Some("e".into())]
        );
    }

    #[test]
    fn refuses_definitions_that_are_not_a_plain_select_list() {
        assert!(base_columns("SELECT DISTINCT a FROM t").is_none());
        assert!(base_columns("VALUES (1)").is_none());
        assert!(base_columns("SELECT a").is_none());
    }

    #[test]
    fn the_key_needs_every_primary_key_column_exposed() {
        let base = vec![Some("id".to_string()), Some("tenant".to_string()), None, Some("note".to_string())];
        let cols: Vec<String> = ["key", "t", "calc", "note"].iter().map(|s| s.to_string()).collect();
        assert_eq!(key_columns(&base, &cols, &["tenant".into(), "id".into()]), Some(vec!["t".to_string(), "key".to_string()]));
        assert_eq!(key_columns(&base, &cols, &["id".into(), "missing".into()]), None);
        assert_eq!(key_columns(&base, &cols, &[]), None);
        assert_eq!(key_columns(&base, &cols[..3], &["id".into()]), None);
    }
}
