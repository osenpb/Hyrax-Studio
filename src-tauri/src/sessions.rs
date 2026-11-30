//! Sesiones abiertas: un solo mapa, con una entrada por conexión guardada (`docs/MULTI-ENGINE.md`, paso 2).
//!
//! Cada entrada es un `Engine` que gestiona sus propias subsesiones: PostgreSQL abre una por base de datos
//! (`PostgresServer`), MongoDB un cliente (`MongoSession`). Los comandos siguen recibiendo la misma clave de
//! antes (`id` de la conexión, o `id::base` para PostgreSQL) y solo cambia cómo se encuentra la sesión.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::db::Session;
use crate::mongo::MongoSession;

/// Lo que todas las sesiones tienen en común: poder recuperarse con su tipo concreto. Lo demás (capacidades,
/// cancelar, versión) se añade al contrato cuando una pantalla lo necesite.
pub trait Engine: Send + Sync + 'static {
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
}

impl Engine for MongoSession {
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Engine for crate::kv::KvSession {
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

/// Un servidor PostgreSQL: una sesión por base de datos abierta, porque PostgreSQL no cambia de base dentro de una sesión.
#[derive(Default)]
pub struct PostgresServer {
    databases: Mutex<HashMap<String, Arc<Session>>>,
}

impl Engine for PostgresServer {
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl PostgresServer {
    fn get(&self, database: &str) -> Option<Arc<Session>> {
        self.databases.lock().unwrap().get(database).cloned()
    }
}

/// La clave de una sesión de PostgreSQL es `id::base`; el id de la conexión no contiene `::`.
pub fn split_key(key: &str) -> Option<(&str, &str)> {
    key.split_once("::")
}

/// Mapa único de conexiones abiertas, por id de la conexión guardada.
#[derive(Default)]
pub struct Sessions {
    map: Mutex<HashMap<String, Arc<dyn Engine>>>,
}

impl Sessions {
    fn entry(&self, id: &str) -> Option<Arc<dyn Engine>> {
        self.map.lock().unwrap().get(id).cloned()
    }

    /// La sesión de `id` si es del tipo pedido; `None` si no existe o es de otro motor.
    pub fn get<T: Engine>(&self, id: &str) -> Option<Arc<T>> {
        self.entry(id)?.into_any().downcast::<T>().ok()
    }

    pub fn insert(&self, id: &str, session: Arc<dyn Engine>) {
        let old = self.map.lock().unwrap().insert(id.to_string(), session);
        drop(old);
    }

    /// Cierra todas las sesiones de una conexión (todas sus bases, en PostgreSQL).
    pub fn remove(&self, id: &str) {
        let old = self.map.lock().unwrap().remove(id);
        drop(old);
    }

    /// Cierra la sesión de `id` solo si es del tipo pedido: un comando de un motor no debe cerrar la de otro.
    pub fn remove_typed<T: Engine>(&self, id: &str) {
        let mut map = self.map.lock().unwrap();
        let same = map.get(id).cloned().is_some_and(|e| e.into_any().downcast::<T>().is_ok());
        let old = if same { map.remove(id) } else { None };
        drop(map);
        drop(old);
    }

    pub fn clear(&self) {
        let old = std::mem::take(&mut *self.map.lock().unwrap());
        drop(old);
    }

    // --- PostgreSQL: subsesiones por base ---------------------------------------------------------

    fn server(&self, id: &str) -> Option<Arc<PostgresServer>> {
        self.get::<PostgresServer>(id)
    }

    /// La sesión de una base (`id::base`).
    pub fn pg(&self, key: &str) -> Option<Arc<Session>> {
        let (id, database) = split_key(key)?;
        self.server(id)?.get(database)
    }

    /// Guarda la sesión de una base y devuelve la que reemplazó, si la había.
    pub fn pg_insert(&self, key: &str, session: Arc<Session>) -> Option<Arc<Session>> {
        let (id, database) = split_key(key)?;
        // Se inserta con el mapa tomado: así un `pg_remove` no puede retirar el servidor justo antes.
        let mut map = self.map.lock().unwrap();
        let server = match map.get(id).cloned().and_then(|e| e.into_any().downcast::<PostgresServer>().ok()) {
            Some(server) => server,
            None => {
                let server = Arc::new(PostgresServer::default());
                map.insert(id.to_string(), server.clone());
                server
            }
        };
        let old = server.databases.lock().unwrap().insert(database.to_string(), session);
        old
    }

    /// Cierra la sesión de una base; si era la última del servidor, el servidor deja de estar conectado.
    pub fn pg_remove(&self, key: &str) -> Option<Arc<Session>> {
        let (id, database) = split_key(key)?;
        let server = self.server(id)?;
        let (old, empty) = {
            let mut databases = server.databases.lock().unwrap();
            (databases.remove(database), databases.is_empty())
        };
        if empty {
            self.remove_if_server_is_empty(id);
        }
        old
    }

    fn remove_if_server_is_empty(&self, id: &str) {
        let mut map = self.map.lock().unwrap();
        let empty = map
            .get(id)
            .cloned()
            .and_then(|e| e.into_any().downcast::<PostgresServer>().ok())
            .is_some_and(|s| s.databases.lock().unwrap().is_empty());
        if empty {
            map.remove(id);
        }
    }

    /// Las sesiones abiertas de un servidor, con el nombre de su base.
    pub fn pg_of(&self, id: &str) -> Vec<(String, Arc<Session>)> {
        match self.server(id) {
            Some(server) => server.databases.lock().unwrap().iter().map(|(d, s)| (d.clone(), s.clone())).collect(),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    impl Engine for Fake {
        fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
            self
        }
    }

    #[test]
    fn the_key_of_a_postgres_session_is_the_connection_and_the_database() {
        assert_eq!(split_key("abc::shop"), Some(("abc", "shop")));
        // Un nombre de base con `::` no confunde: el id va hasta el primero.
        assert_eq!(split_key("abc::a::b"), Some(("abc", "a::b")));
        assert_eq!(split_key("sin-base"), None);
    }

    #[test]
    fn one_map_holds_every_engine_and_returns_each_with_its_own_type() {
        let sessions = Sessions::default();
        sessions.insert("pg", Arc::new(PostgresServer::default()));
        sessions.insert("fake", Arc::new(Fake));

        assert!(sessions.get::<PostgresServer>("pg").is_some());
        assert!(sessions.get::<Fake>("fake").is_some());
        // Pedir una conexión con el tipo de otro motor no la devuelve.
        assert!(sessions.get::<Fake>("pg").is_none());
        assert!(sessions.get::<PostgresServer>("fake").is_none());
        assert!(sessions.get::<Fake>("no-existe").is_none());
    }

    #[test]
    fn removing_and_clearing_close_connections() {
        let sessions = Sessions::default();
        sessions.insert("a", Arc::new(Fake));
        sessions.insert("b", Arc::new(Fake));
        sessions.remove("a");
        assert!(sessions.get::<Fake>("a").is_none());
        assert!(sessions.get::<Fake>("b").is_some());
        sessions.clear();
        assert!(sessions.get::<Fake>("b").is_none());
    }

    #[test]
    fn closing_by_type_never_closes_another_engine() {
        struct Other;
        impl Engine for Other {
            fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
                self
            }
        }
        let sessions = Sessions::default();
        sessions.insert("x", Arc::new(Fake));
        sessions.remove_typed::<Other>("x");
        assert!(sessions.get::<Fake>("x").is_some());
        sessions.remove_typed::<Fake>("x");
        assert!(sessions.get::<Fake>("x").is_none());
        sessions.remove_typed::<Fake>("x");
    }

    #[test]
    fn a_postgres_key_without_an_open_server_finds_nothing() {
        let sessions = Sessions::default();
        assert!(sessions.pg("abc::shop").is_none());
        assert!(sessions.pg("sin-base").is_none());
        assert!(sessions.pg_remove("abc::shop").is_none());
        assert!(sessions.pg_of("abc").is_empty());
        // Un id que es de otro motor no se toma por un servidor PostgreSQL.
        sessions.insert("abc", Arc::new(Fake));
        assert!(sessions.pg("abc::shop").is_none());
    }
}
