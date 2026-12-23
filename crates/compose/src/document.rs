use serde_json::{Map, Value};

use crate::{
    ComposeSource, Rejected,
    reader::{Reader, is_blank, shown},
    sources::path_inside,
};

const MAX_DEPTH: usize = 8;
const SECTIONS: [&str; 5] = ["services", "volumes", "networks", "configs", "secrets"];
const REPLACED_LISTS: [&str; 3] = ["command", "entrypoint", "test"];

type Document = Map<String, Value>;

pub fn load(reader: &mut Reader<'_>, source: &ComposeSource<'_>) -> Result<Document, Rejected> {
    load_file(
        reader,
        source,
        source.path,
        directory_of(source.path),
        MAX_DEPTH,
    )
}

fn load_file(
    reader: &mut Reader<'_>,
    source: &ComposeSource<'_>,
    path: &str,
    directory: &str,
    depth: usize,
) -> Result<Document, Rejected> {
    let Some(text) = reader.file(path) else {
        return Ok(Document::new());
    };
    if depth == 0 {
        reader.reject(path, "is nested too deeply.");
        return Ok(Document::new());
    }
    let mut document = parse(path, &text)?;
    for (section, value) in &mut document {
        if section == "include" {
            reader.expand_all("include", value);
        }
    }
    let mut own = Document::new();
    for section in SECTIONS {
        let mut entries = reader.section(&mut document, section);
        for (name, entry) in &mut entries {
            let place = match section {
                "services" => shown(name),
                _ => format!("{section}.{}", shown(name)),
            };
            if !has_profile(entry) {
                reader.expand_all(&place, entry);
            }
            anchor(section, entry, directory);
        }
        own.insert(section.to_owned(), Value::Object(entries));
    }
    let included = document.remove("include").unwrap_or_default();
    for (key, value) in &document {
        if !matches!(key.as_str(), "name" | "version") && !key.starts_with("x-") {
            reader.ignore_key("compose", key, value);
        }
    }
    extend_services(reader, source, &mut own, path, depth)?;
    let mut combined = Document::new();
    for entry in included.as_array().into_iter().flatten() {
        let document = include(reader, source, entry, directory, depth)?;
        combined = merge_documents(combined, document);
    }
    Ok(merge_documents(combined, own))
}

fn include(
    reader: &mut Reader<'_>,
    source: &ComposeSource<'_>,
    entry: &Value,
    directory: &str,
    depth: usize,
) -> Result<Document, Rejected> {
    let paths = match entry.get("path").unwrap_or(entry) {
        Value::Array(paths) => paths.clone(),
        path => vec![path.clone()],
    };
    let mut paths_inside = Vec::new();
    for path in &paths {
        let path = path.as_str().and_then(|path| path_inside(directory, path));
        match path {
            Some(path) => paths_inside.push(path),
            None => reader.reject("include", "must be a path inside the repository."),
        }
    }
    let project = entry
        .get("project_directory")
        .and_then(Value::as_str)
        .and_then(|path| path_inside(directory, path));
    let first = paths_inside.first().cloned().unwrap_or_default();
    let project = project.unwrap_or_else(|| directory_of(&first).to_owned());
    let mut combined = Document::new();
    for path in &paths_inside {
        let document = load_file(reader, source, path, &project, depth - 1)?;
        combined = merge_documents(combined, document);
    }
    Ok(combined)
}

fn extend_services(
    reader: &mut Reader<'_>,
    source: &ComposeSource<'_>,
    document: &mut Document,
    path: &str,
    depth: usize,
) -> Result<(), Rejected> {
    let services = document.get("services").cloned().unwrap_or_default();
    let mut extended = Document::new();
    for (name, service) in services.as_object().into_iter().flatten() {
        let service = extend(reader, source, &services, service.clone(), path, depth)?;
        extended.insert(name.clone(), service);
    }
    document.insert("services".to_owned(), Value::Object(extended));
    Ok(())
}

fn extend(
    reader: &mut Reader<'_>,
    source: &ComposeSource<'_>,
    services: &Value,
    mut service: Value,
    path: &str,
    depth: usize,
) -> Result<Value, Rejected> {
    let extends = service
        .as_object_mut()
        .and_then(|service| service.remove("extends"));
    let Some(extends) = extends else {
        return Ok(service);
    };
    let name = extends
        .get("service")
        .unwrap_or(&extends)
        .as_str()
        .unwrap_or_default();
    let base = match extends.get("file").and_then(Value::as_str) {
        Some(file) => {
            let Some(file) = path_inside(directory_of(path), file) else {
                reader.reject("extends", "must use a file inside the repository.");
                return Ok(service);
            };
            let directory = directory_of(&file).to_owned();
            let document = load_file(reader, source, &file, &directory, depth - 1)?;
            document
                .get("services")
                .and_then(|services| services.get(name))
                .cloned()
        }
        None if depth > 1 => match services.get(name) {
            Some(base) => Some(extend(
                reader,
                source,
                services,
                base.clone(),
                path,
                depth - 1,
            )?),
            None => None,
        },
        None => None,
    };
    if base.is_none() {
        reader.reject("extends", "uses a service that does not exist.");
    }
    Ok(merge("", base.unwrap_or_default(), service))
}

fn merge_documents(base: Document, over: Document) -> Document {
    match merge("", Value::Object(base), Value::Object(over)) {
        Value::Object(document) => document,
        _ => Document::new(),
    }
}

fn merge(key: &str, base: Value, over: Value) -> Value {
    match (base, over) {
        (Value::Object(mut base), Value::Object(over)) => {
            for (key, value) in over {
                let merged = match base.remove(&key) {
                    Some(existing) => merge(&key, existing, value),
                    None => value,
                };
                base.insert(key, merged);
            }
            Value::Object(base)
        }
        (Value::Array(mut base), Value::Array(over)) if !REPLACED_LISTS.contains(&key) => {
            base.extend(over);
            Value::Array(base)
        }
        (Value::Object(base), Value::Array(over)) => merge(key, Value::Object(base), keyed(over)),
        (Value::Array(base), Value::Object(over)) => merge(key, keyed(base), Value::Object(over)),
        (base, Value::Null) => base,
        (_, over) => over,
    }
}

fn keyed(entries: Vec<Value>) -> Value {
    let entries = entries.into_iter().filter_map(|entry| {
        let text = entry.as_str()?;
        Some(match text.split_once('=') {
            Some((name, value)) => (name.to_owned(), Value::from(value)),
            None => (text.to_owned(), Value::Null),
        })
    });
    Value::Object(entries.collect())
}

fn anchor(section: &str, entry: &mut Value, directory: &str) {
    let Some(settings) = entry.as_object_mut() else {
        return;
    };
    if section != "services" {
        anchor_path(settings.get_mut("file"), directory);
        return;
    }
    match settings.get_mut("build") {
        Some(Value::Object(build)) => {
            let context = build.entry("context").or_insert_with(|| Value::from("."));
            anchor_path(Some(context), directory);
        }
        build => anchor_path(build, directory),
    }
    match settings.get_mut("env_file") {
        Some(Value::Array(entries)) => {
            for entry in entries {
                anchor_entry(entry, "path", directory);
            }
        }
        Some(entry) => anchor_entry(entry, "path", directory),
        None => {}
    }
    for mount in settings
        .get_mut("volumes")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Value::String(text) = mount {
            if let Some((source, rest)) = text.split_once(':')
                && source.starts_with('.')
            {
                *text = format!("{}:{rest}", anchored(directory, source));
            }
        } else if mount.get("type").and_then(Value::as_str) == Some("bind") {
            anchor_entry(mount, "source", directory);
        }
    }
}

fn anchor_entry(entry: &mut Value, key: &str, directory: &str) {
    match entry {
        Value::Object(settings) => anchor_path(settings.get_mut(key), directory),
        entry => anchor_path(Some(entry), directory),
    }
}

fn anchor_path(value: Option<&mut Value>, directory: &str) {
    if let Some(Value::String(path)) = value {
        *path = anchored(directory, path);
    }
}

fn anchored(directory: &str, path: &str) -> String {
    if path.starts_with(['/', '~']) || path.contains(':') {
        return path.to_owned();
    }
    path_inside(directory, path).map_or_else(|| path.to_owned(), |path| format!("./{path}"))
}

fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

pub fn has_profile(service: &Value) -> bool {
    service
        .get("profiles")
        .is_some_and(|profiles| !is_blank(profiles))
}

fn parse(path: &str, text: &str) -> Result<Document, Rejected> {
    let options = serde_saphyr::options! {
        strict_booleans: true,
        with_snippet: false,
    };
    let parsed: Result<Value, _> = serde_saphyr::from_str_with_options(text, options);
    match parsed {
        Ok(Value::Object(file)) => Ok(file),
        Ok(_) => Err(Rejected(vec![format!("{path}: the file is empty.")])),
        Err(error) => {
            let place = error.location().map_or_else(String::new, |location| {
                format!(" in line {}, column {}", location.line(), location.column())
            });
            Err(Rejected(vec![format!(
                "{path}: the file is not valid YAML{place}."
            )]))
        }
    }
}
