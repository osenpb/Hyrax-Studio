//! Familia relacional (`docs/MULTI-ENGINE.md`, paso 3): lo que comparten los motores relacionales.
//!
//! Aquí vive el dialecto: las diferencias pequeñas de sintaxis entre motores. Regla del paso: **mover, no reescribir**.

/// Diferencias pequeñas de sintaxis entre motores relacionales (Strategy dentro del adaptador).
pub trait Dialect: Send + Sync {
    /// Cita un identificador (tabla, columna, esquema).
    fn quote_ident(&self, name: &str) -> String;
    /// Escribe una cadena como literal SQL.
    fn quote_literal(&self, value: &str) -> String;
}

/// PostgreSQL: identificadores con comillas dobles y literales con `E'…'` si llevan barra invertida.
pub struct PostgresDialect;

impl Dialect for PostgresDialect {
    fn quote_ident(&self, name: &str) -> String {
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    fn quote_literal(&self, value: &str) -> String {
        if value.contains('\\') {
            format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
        } else {
            format!("'{}'", value.replace('\'', "''"))
        }
    }
}

pub static POSTGRES: PostgresDialect = PostgresDialect;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_quotes_identifiers_doubling_the_quotes() {
        assert_eq!(POSTGRES.quote_ident("orders"), "\"orders\"");
        assert_eq!(POSTGRES.quote_ident("we\"ird"), "\"we\"\"ird\"");
        assert_eq!(POSTGRES.quote_ident("a b;drop"), "\"a b;drop\"");
    }

    #[test]
    fn postgres_literals_escape_quotes_and_use_the_e_form_with_backslashes() {
        assert_eq!(POSTGRES.quote_literal("it's"), "'it''s'");
        assert_eq!(POSTGRES.quote_literal("a\\b"), "E'a\\\\b'");
        assert_eq!(POSTGRES.quote_literal("a\\'b"), "E'a\\\\''b'");
    }
}
