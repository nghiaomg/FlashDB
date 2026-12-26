use serde_json::{Map, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::backend::db::default_root;

pub struct Store {
    path: PathBuf,
    data: Mutex<Value>,
}

impl Store {
    pub fn open(path: PathBuf) -> Store {
        let loaded = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .filter(Value::is_object);
        let mut data = loaded.unwrap_or_else(default_root);
        merge_defaults(&mut data, default_root());
        Store {
            path,
            data: Mutex::new(data),
        }
    }

    pub fn get(&self, key: &str) -> Value {
        let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        get_path(&data, key).cloned().unwrap_or(Value::Null)
    }

    pub fn set(&self, key: &str, value: Value) {
        let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        set_path(&mut data, key, value);
        self.persist(&data);
    }

    pub fn delete(&self, key: &str) {
        let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
        remove_path(&mut data, &parts);
        self.persist(&data);
    }

    fn persist(&self, data: &Value) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(data) {
            let _ = fs::write(&self.path, text);
        }
    }
}

fn get_path<'a>(data: &'a Value, key: &str) -> Option<&'a Value> {
    let mut current = data;
    for part in key.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

fn set_path(root: &mut Value, key: &str, value: Value) {
    let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        *root = value;
        return;
    }
    let mut current = root;
    for (index, part) in parts.iter().enumerate() {
        if index + 1 == parts.len() {
            if let Some(map) = current.as_object_mut() {
                map.insert(part.to_string(), value);
            }
            return;
        }
        if !current.is_object() {
            *current = Value::Object(Map::new());
        }
        let map = current.as_object_mut().expect("object");
        current = map
            .entry(part.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
}

fn remove_path(value: &mut Value, parts: &[&str]) {
    let Some((head, rest)) = parts.split_first() else {
        return;
    };
    let Some(map) = value.as_object_mut() else {
        return;
    };
    if rest.is_empty() {
        map.remove(*head);
    } else if let Some(child) = map.get_mut(*head) {
        remove_path(child, rest);
    }
}

fn merge_defaults(target: &mut Value, defaults: Value) {
    match (target, defaults) {
        (Value::Object(target_map), Value::Object(default_map)) => {
            for (key, default_value) in default_map {
                match target_map.get_mut(&key) {
                    Some(existing) => merge_defaults(existing, default_value),
                    None => {
                        target_map.insert(key, default_value);
                    }
                }
            }
        }
        _ => {}
    }
}
