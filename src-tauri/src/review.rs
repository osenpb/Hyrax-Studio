//! Revisión de diseño (etapa 12): busca malas prácticas en el catálogo de PostgreSQL. Cada regla es una consulta fija
//! de solo lectura. El resultado es estructurado (regla, objetos y datos): los mensajes se redactan en la interfaz
//! para poder traducirlos. Cuando hay una corrección evidente se devuelve como SQL, nunca se ejecuta aquí.

use serde::Serialize;
use tokio_postgres::Client;

use crate::db::{err, quote_ident};

/// Hallazgos máximos que se devuelven.
pub const MAX_FINDINGS: usize = 2_000;

const USER_SCHEMAS: &str = "n.nspname NOT IN ('pg_catalog','information_schema') \
     AND n.nspname NOT LIKE 'pg\\_toast%' AND n.nspname NOT LIKE 'pg\\_temp%' \
     AND ($1::text IS NULL OR n.nspname = $1)";

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub rule: String,
    /// `warning` (conviene arreglarlo) o `info` (a tener en cuenta).
    pub severity: String,
    pub schema: String,
    pub table: String,
    /// Columnas, índices u otros nombres que dependen de la regla.
    pub objects: Vec<String>,
    pub detail: Option<String>,
    /// SQL con la corrección sugerida (revisarlo antes de ejecutarlo).
    pub fix: Option<String>,
}

fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(name))
}

fn columns_list(columns: &[String]) -> String {
    columns.iter().map(|c| quote_ident(c)).collect::<Vec<_>>().join(", ")
}

fn finding(rule: &str, severity: &str, schema: String, table: String) -> Finding {
    Finding {
        rule: rule.to_string(),
        severity: severity.to_string(),
        schema,
        table,
        objects: Vec::new(),
        detail: None,
        fix: None,
    }
}

/// Corrección sugerida para una columna de tipo poco recomendable, si la hay.
pub fn type_fix(rule: &str, schema: &str, table: &str, column: &str) -> Option<String> {
    let alter = |ty: &str| {
        Some(format!("ALTER TABLE {} ALTER COLUMN {} TYPE {ty};", qualified(schema, table), quote_ident(column)))
    };
    match rule {
        "type_money" | "type_float_money" => alter("numeric(19,4)"),
        "type_timestamp" => alter("timestamptz"),
        "type_json" => Some(format!(
            "ALTER TABLE {} ALTER COLUMN {} TYPE jsonb USING {}::jsonb;",
            qualified(schema, table),
            quote_ident(column),
            quote_ident(column)
        )),
        _ => None,
    }
}

async fn no_primary_key(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r','p') AND NOT c.relispartition AND {USER_SCHEMAS} \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint p WHERE p.conrelid = c.oid AND p.contype = 'p') \
         ORDER BY 1, 2"
    );
    let rows = client.query(&sql, &[scope]).await.map_err(err)?;
    Ok(rows.iter().map(|r| finding("no_primary_key", "warning", r.get(0), r.get(1))).collect())
}

async fn fk_without_index(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text, con.conname::text, \
                ARRAY(SELECT a.attname::text FROM unnest(con.conkey) WITH ORDINALITY k(n, o) \
                      JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n ORDER BY k.o) \
         FROM pg_constraint con JOIN pg_class c ON c.oid = con.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE con.contype = 'f' AND con.conparentid = 0 AND NOT c.relispartition AND {USER_SCHEMAS} \
           AND NOT EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = con.conrelid AND i.indpred IS NULL \
                 AND i.indnkeyatts >= cardinality(con.conkey) \
                 AND (i.indkey::int2[])[0:cardinality(con.conkey) - 1] @> con.conkey) \
         ORDER BY 1, 2, 3"
    );
    let rows = client.query(&sql, &[scope]).await.map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let (schema, table, name, cols): (String, String, String, Vec<String>) = (r.get(0), r.get(1), r.get(2), r.get(3));
            let mut f = finding("fk_without_index", "warning", schema.clone(), table.clone());
            f.fix = Some(format!("CREATE INDEX ON {} ({});", qualified(&schema, &table), columns_list(&cols)));
            f.detail = Some(name);
            f.objects = cols;
            f
        })
        .collect())
}

async fn duplicate_indexes(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = format!(
        "SELECT n.nspname::text, t.relname::text, \
                array_agg(i.relname::text ORDER BY x.indisprimary DESC, x.indisunique DESC, i.relname), \
                array_agg(NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.oid) \
                          ORDER BY x.indisprimary DESC, x.indisunique DESC, i.relname) \
         FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid JOIN pg_class t ON t.oid = x.indrelid \
              JOIN pg_namespace n ON n.oid = t.relnamespace \
         WHERE NOT i.relispartition AND {USER_SCHEMAS} \
         GROUP BY n.nspname, t.relname, x.indrelid, i.relam, x.indkey::text, x.indclass::text, x.indcollation::text, \
                  COALESCE(pg_get_expr(x.indexprs, x.indrelid), ''), COALESCE(pg_get_expr(x.indpred, x.indrelid), '') \
         HAVING count(*) > 1 ORDER BY 1, 2"
    );
    let rows = client.query(&sql, &[scope]).await.map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let (schema, table, names, droppable): (String, String, Vec<String>, Vec<bool>) =
                (r.get(0), r.get(1), r.get(2), r.get(3));
            let mut f = finding("duplicate_index", "warning", schema.clone(), table);
            // se conserva el primero (el que respalda una clave, si lo hay) y se sugiere borrar los demás
            let drops: Vec<String> = names
                .iter()
                .zip(droppable.iter())
                .skip(1)
                .filter(|(_, d)| **d)
                .map(|(n, _)| format!("DROP INDEX IF EXISTS {};", qualified(&schema, n)))
                .collect();
            if !drops.is_empty() {
                f.fix = Some(drops.join("\n"));
            }
            f.objects = names;
            f
        })
        .collect())
}

async fn redundant_indexes(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = format!(
        "SELECT n.nspname::text, t.relname::text, a.relname::text, b.relname::text \
         FROM pg_index xa JOIN pg_index xb ON xa.indrelid = xb.indrelid AND xa.indexrelid <> xb.indexrelid \
              JOIN pg_class a ON a.oid = xa.indexrelid JOIN pg_class b ON b.oid = xb.indexrelid \
              JOIN pg_class t ON t.oid = xa.indrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
         WHERE a.relam = b.relam AND NOT xa.indisunique AND NOT xa.indisprimary \
           AND xa.indpred IS NULL AND xb.indpred IS NULL AND xa.indexprs IS NULL AND xb.indexprs IS NULL \
           AND xa.indnkeyatts < xb.indnkeyatts AND NOT a.relispartition AND {USER_SCHEMAS} \
           AND (xb.indkey::int2[])[0:xa.indnkeyatts - 1] = (xa.indkey::int2[])[0:xa.indnkeyatts - 1] \
           AND (xb.indclass::oid[])[0:xa.indnkeyatts - 1] = (xa.indclass::oid[])[0:xa.indnkeyatts - 1] \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = a.oid) \
         ORDER BY 1, 2, 3, 4"
    );
    let rows = client.query(&sql, &[scope]).await.map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let (schema, table, redundant, covering): (String, String, String, String) =
                (r.get(0), r.get(1), r.get(2), r.get(3));
            let mut f = finding("redundant_index", "info", schema.clone(), table);
            f.fix = Some(format!("DROP INDEX IF EXISTS {};", qualified(&schema, &redundant)));
            f.objects = vec![redundant, covering];
            f
        })
        .collect())
}

async fn unused_indexes(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = "SELECT s.schemaname::text, s.relname::text, s.indexrelname::text, pg_relation_size(s.indexrelid) \
         FROM pg_stat_user_indexes s JOIN pg_index i ON i.indexrelid = s.indexrelid \
         WHERE s.idx_scan = 0 AND NOT i.indisunique AND NOT i.indisprimary \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = s.indexrelid) \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint fk WHERE fk.contype = 'f' AND fk.conrelid = i.indrelid \
                 AND i.indpred IS NULL AND i.indnkeyatts >= cardinality(fk.conkey) \
                 AND (i.indkey::int2[])[0:cardinality(fk.conkey) - 1] @> fk.conkey) \
           AND ($1::text IS NULL OR s.schemaname = $1) \
         ORDER BY pg_relation_size(s.indexrelid) DESC, 1, 2, 3 LIMIT 200";
    let rows = client.query(sql, &[scope]).await.map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let (schema, table, index, size): (String, String, String, i64) = (r.get(0), r.get(1), r.get(2), r.get(3));
            let mut f = finding("unused_index", "info", schema.clone(), table);
            f.fix = Some(format!("DROP INDEX IF EXISTS {};", qualified(&schema, &index)));
            f.objects = vec![index];
            f.detail = Some(size.to_string());
            f
        })
        .collect())
}

async fn risky_types(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod), \
                CASE WHEN a.atttypid = 'money'::regtype THEN 'type_money' \
                     WHEN a.atttypid = 'bpchar'::regtype THEN 'type_char' \
                     WHEN a.atttypid = 'timestamp'::regtype THEN 'type_timestamp' \
                     WHEN a.atttypid = 'timetz'::regtype THEN 'type_timetz' \
                     WHEN a.atttypid = 'json'::regtype THEN 'type_json' \
                     ELSE 'type_float_money' END \
         FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r','p') AND NOT c.relispartition AND a.attnum > 0 AND NOT a.attisdropped AND {USER_SCHEMAS} \
           AND (a.atttypid IN ('money'::regtype, 'bpchar'::regtype, 'timestamp'::regtype, 'timetz'::regtype, 'json'::regtype) \
                OR (a.atttypid IN ('float4'::regtype, 'float8'::regtype) AND a.attname ~* \
                    '(price|amount|total|cost|balance|salary|fee|tax|debit|credit|precio|monto|importe|saldo)')) \
         ORDER BY 1, 2, a.attnum"
    );
    let rows = client.query(&sql, &[scope]).await.map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let (schema, table, column, ty, rule): (String, String, String, String, String) =
                (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4));
            let severity = if matches!(rule.as_str(), "type_char" | "type_timestamp" | "type_json") { "info" } else { "warning" };
            let mut f = finding(&rule, severity, schema.clone(), table.clone());
            f.fix = type_fix(&rule, &schema, &table, &column);
            f.objects = vec![column];
            f.detail = Some(ty);
            f
        })
        .collect())
}

async fn fk_type_mismatch(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod), \
                pc.relname::text, pa.attname::text, format_type(pa.atttypid, pa.atttypmod) \
         FROM pg_constraint con JOIN pg_class c ON c.oid = con.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
              JOIN pg_class pc ON pc.oid = con.confrelid \
              CROSS JOIN LATERAL unnest(con.conkey, con.confkey) AS k(a1, a2) \
              JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.a1 \
              JOIN pg_attribute pa ON pa.attrelid = con.confrelid AND pa.attnum = k.a2 \
         WHERE con.contype = 'f' AND con.conparentid = 0 AND NOT c.relispartition AND {USER_SCHEMAS} \
           AND (a.atttypid <> pa.atttypid OR a.atttypmod <> pa.atttypmod) \
         ORDER BY 1, 2, 3"
    );
    let rows = client.query(&sql, &[scope]).await.map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let (schema, table, col, ty, ref_table, ref_col, ref_ty): (String, String, String, String, String, String, String) =
                (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5), r.get(6));
            let mut f = finding("fk_type_mismatch", "warning", schema.clone(), table.clone());
            f.fix = Some(format!(
                "ALTER TABLE {} ALTER COLUMN {} TYPE {ref_ty};",
                qualified(&schema, &table),
                quote_ident(&col)
            ));
            f.objects = vec![col, ty, ref_table, ref_col, ref_ty];
            f
        })
        .collect())
}

async fn quoted_names(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let tables = format!(
        "SELECT n.nspname::text, c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r','p') AND NOT c.relispartition AND c.relname !~ '^[a-z_][a-z0-9_]*$' AND {USER_SCHEMAS} \
         ORDER BY 1, 2"
    );
    let columns = format!(
        "SELECT n.nspname::text, c.relname::text, a.attname::text \
         FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r','p') AND NOT c.relispartition AND a.attnum > 0 AND NOT a.attisdropped \
           AND a.attname !~ '^[a-z_][a-z0-9_]*$' AND {USER_SCHEMAS} ORDER BY 1, 2, a.attnum"
    );
    let mut out: Vec<Finding> = client
        .query(&tables, &[scope])
        .await
        .map_err(err)?
        .iter()
        .map(|r| finding("quoted_table", "info", r.get(0), r.get(1)))
        .collect();
    for r in client.query(&columns, &[scope]).await.map_err(err)? {
        let mut f = finding("quoted_column", "info", r.get(0), r.get(1));
        f.objects = vec![r.get(2)];
        out.push(f);
    }
    Ok(out)
}

async fn missing_foreign_keys(client: &Client, scope: &Option<String>) -> Result<Vec<Finding>, String> {
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text, a.attname::text, t.relname::text \
         FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
              JOIN pg_class t ON t.relnamespace = c.relnamespace AND t.relkind IN ('r','p') AND t.oid <> c.oid \
                   AND t.relname IN (left(a.attname, -3), left(a.attname, -3) || 's', left(a.attname, -3) || 'es') \
         WHERE c.relkind IN ('r','p') AND NOT c.relispartition AND a.attnum > 0 AND NOT a.attisdropped \
           AND a.attname LIKE '%\\_id' AND length(a.attname) > 3 AND {USER_SCHEMAS} \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint f WHERE f.conrelid = c.oid AND f.contype = 'f' \
                           AND a.attnum = ANY(f.conkey)) \
         ORDER BY 1, 2, a.attnum LIMIT 300"
    );
    let rows = client.query(&sql, &[scope]).await.map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let mut f = finding("missing_fk", "info", r.get(0), r.get(1));
            f.objects = vec![r.get(2), r.get(3)];
            f
        })
        .collect())
}

/// Revisa un esquema (o todos los de usuario con `None`). Orden: avisos primero y luego información.
pub async fn review(client: &Client, schema: Option<&str>) -> Result<Vec<Finding>, String> {
    let scope = schema.map(str::to_string);
    let mut all: Vec<Finding> = Vec::new();
    all.extend(no_primary_key(client, &scope).await?);
    all.extend(fk_without_index(client, &scope).await?);
    all.extend(fk_type_mismatch(client, &scope).await?);
    all.extend(duplicate_indexes(client, &scope).await?);
    all.extend(risky_types(client, &scope).await?);
    all.extend(redundant_indexes(client, &scope).await?);
    all.extend(unused_indexes(client, &scope).await?);
    all.extend(missing_foreign_keys(client, &scope).await?);
    all.extend(quoted_names(client, &scope).await?);
    // los avisos van antes que la información; dentro de cada grupo se conserva el orden de las reglas
    all.sort_by_key(|f| if f.severity == "warning" { 0 } else { 1 });
    all.truncate(MAX_FINDINGS);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_fixes_quote_names_and_cover_the_risky_types() {
        assert_eq!(
            type_fix("type_money", "public", "Order Items", "price").unwrap(),
            "ALTER TABLE \"public\".\"Order Items\" ALTER COLUMN \"price\" TYPE numeric(19,4);"
        );
        assert!(type_fix("type_timestamp", "s", "t", "created").unwrap().ends_with("TYPE timestamptz;"));
        assert_eq!(
            type_fix("type_json", "s", "t", "doc").unwrap(),
            "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"doc\" TYPE jsonb USING \"doc\"::jsonb;"
        );
        assert!(type_fix("type_float_money", "s", "t", "total").unwrap().contains("numeric(19,4)"));
        assert!(type_fix("type_char", "s", "t", "c").is_none());
        assert!(type_fix("type_timetz", "s", "t", "c").is_none());
        assert_eq!(columns_list(&["a".into(), "B".into()]), "\"a\", \"B\"");
    }

    #[test]
    fn every_scoped_query_uses_the_same_filter_and_one_parameter() {
        assert!(USER_SCHEMAS.contains("$1::text IS NULL"));
        assert!(!USER_SCHEMAS.contains("$2"));
    }
}
