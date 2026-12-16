use std::collections::BTreeMap;

use crate::types::SqlType;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnDef {
    pub name: String,
    pub ty: SqlType,
    pub nullable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableSchema {
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub primary_key: Option<usize>,
}

impl TableSchema {
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    TableAlreadyExists(String),
    TableNotFound(String),
    DuplicateColumn(String),
    MigrationOutOfOrder { version: u64, latest: u64 },
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    tables: BTreeMap<String, TableSchema>,
    applied_migrations: BTreeMap<u64, String>,
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_table(&mut self, schema: TableSchema) -> Result<(), CatalogError> {
        let key = schema.name.to_ascii_lowercase();
        if self.tables.contains_key(&key) {
            return Err(CatalogError::TableAlreadyExists(schema.name));
        }
        let mut seen = Vec::new();
        for col in &schema.columns {
            let cname = col.name.to_ascii_lowercase();
            if seen.contains(&cname) {
                return Err(CatalogError::DuplicateColumn(col.name.clone()));
            }
            seen.push(cname);
        }
        self.tables.insert(key, schema);
        Ok(())
    }

    pub fn drop_table(&mut self, name: &str) -> Result<(), CatalogError> {
        let key = name.to_ascii_lowercase();
        self.tables
            .remove(&key)
            .map(|_| ())
            .ok_or_else(|| CatalogError::TableNotFound(name.to_string()))
    }

    pub fn add_column(&mut self, table: &str, col: ColumnDef) -> Result<(), CatalogError> {
        let key = table.to_ascii_lowercase();
        let schema = self
            .tables
            .get_mut(&key)
            .ok_or_else(|| CatalogError::TableNotFound(table.to_string()))?;
        if schema.column_index(&col.name).is_some() {
            return Err(CatalogError::DuplicateColumn(col.name));
        }
        schema.columns.push(col);
        Ok(())
    }

    pub fn table(&self, name: &str) -> Option<&TableSchema> {
        self.tables.get(&name.to_ascii_lowercase())
    }

    pub fn table_names(&self) -> Vec<String> {
        self.tables.values().map(|s| s.name.clone()).collect()
    }

    pub fn is_migration_applied(&self, version: u64) -> bool {
        self.applied_migrations.contains_key(&version)
    }

    pub fn record_migration(&mut self, version: u64, name: String) -> Result<bool, CatalogError> {
        if self.applied_migrations.contains_key(&version) {
            return Ok(false);
        }
        if let Some((&latest, _)) = self.applied_migrations.iter().next_back() {
            if version <= latest {
                return Err(CatalogError::MigrationOutOfOrder { version, latest });
            }
        }
        self.applied_migrations.insert(version, name);
        Ok(true)
    }

    pub fn applied_migrations(&self) -> &BTreeMap<u64, String> {
        &self.applied_migrations
    }
}

#[derive(Clone, Debug)]
pub struct Migration {
    pub version: u64,
    pub name: String,
    pub up_sql: String,
}
