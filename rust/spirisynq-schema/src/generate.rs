//! Code generated from schema files, for `schema generate`: a module per type, in Python or
//! TypeScript, that holds the type's schema and builds the type from it. The same generator runs
//! behind every language's command line, so every language reads a schema the same way.
//!
//! A generated module declares nothing: it embeds the schema's text, and builds the type with
//! the language's own reader (`class_from_schema`, `synq.fromSchema`). A Python module has a
//! `.pyi` stub beside it that spells the type out for type checkers.
//!
//! A link to a type among the schemas given is typed by that type's module. Types that link to
//! each other, directly or through others, can't be built one before the other: Python builds
//! them together in one shared module (`classes_from_schemas`), which each type's module
//! re-exports from. TypeScript modules can import each other, so a link names its type through
//! a function, called once every module has loaded.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::str::FromStr;

use spirisynq_yaml::Value;

use crate::read::{child, get, map};
use crate::{DIALECT, TypeSchema};

/// A language `schema generate` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// A `.py` module and a `.pyi` stub per type.
    Python,
    /// A `.ts` module per type.
    TypeScript,
}

impl FromStr for Lang {
    type Err = GenerateError;

    fn from_str(s: &str) -> Result<Lang, GenerateError> {
        match s {
            "python" | "py" => Ok(Lang::Python),
            "ts" | "typescript" => Ok(Lang::TypeScript),
            _ => Err(GenerateError(format!(
                "there's no generator for `{s}`: the languages are python and ts"
            ))),
        }
    }
}

/// A schema file, read.
pub struct Input<'a> {
    /// Its path, for messages; the generated modules name its file.
    pub file: &'a str,
    /// Its text, which the generated module embeds as it is.
    pub text: &'a str,
    /// Its value tree, with a `wasm` loader's source as bytes.
    pub schema: &'a Value,
}

/// A file to write, relative to the output directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub path: String,
    /// The `$id` of the type it's for, or `None` for a module shared by types that link to each
    /// other.
    pub type_id: Option<String>,
    pub contents: String,
}

/// What `generate` makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generated {
    /// In order of path.
    pub files: Vec<Output>,
    /// A message for each link to a type none of the schemas is for.
    pub warnings: Vec<String>,
}

/// Why the schemas given can't be generated from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerateError(pub String);

impl fmt::Display for GenerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GenerateError {}

/// A type's schema, with what generating from it needs.
struct Type<'a> {
    file: &'a str,
    text: &'a str,
    root: &'a [(Value, Value)],
    id: String,
    name: String,
    /// The types it links to among those given, other than itself, by `$id`.
    links: BTreeSet<String>,
}

/// The modules for `inputs`, in `lang`.
pub fn generate(lang: Lang, inputs: &[Input<'_>]) -> Result<Generated, GenerateError> {
    let mut types: Vec<Type<'_>> = Vec::new();
    let mut found: Vec<(usize, String, String)> = Vec::new(); // (from, where, the `$id`)
    let mut warnings = Vec::new();
    for input in inputs {
        let fail = |message: String| GenerateError(format!("{}: {message}", input.file));
        let root = TypeSchema::from_value(input.schema.clone())
            .and_then(|_| map(input.schema, ""))
            .map_err(|e| fail(e.to_string()))?;
        let id = text(get(root, "$id")).expect("a valid schema has an `$id`");
        let name = match text(get(root, "title")) {
            Some(t) if identifier(t) => t.to_string(),
            Some(t) => {
                return Err(fail(format!(
                    "its `title`, {t:?}, names the generated type, so it must be an identifier"
                )));
            }
            None => return Err(fail("it has no `title` to name the generated type".into())),
        };
        if let Some(twin) = types.iter().find(|t| t.id == id || t.name == name) {
            let what = if twin.id == id {
                format!("the type {id}")
            } else {
                format!("types named {name}")
            };
            return Err(fail(format!("{} is also a schema for {what}", twin.file)));
        }
        let mut links = Vec::new();
        collect_links(input.schema, "", &mut links);
        found.extend(
            links
                .into_iter()
                .map(|(at, target)| (types.len(), at, target)),
        );
        let links = BTreeSet::new();
        types.push(Type {
            file: input.file,
            text: input.text,
            root,
            id: id.into(),
            name,
            links,
        });
    }
    let ids: BTreeMap<String, usize> = types
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i))
        .collect();
    for (from, at, target) in found {
        match ids.get(target.as_str()) {
            Some(&to) if to != from => {
                types[from].links.insert(target);
            }
            Some(_) => {}
            None => warnings.push(format!(
                "{}: {} at {at} links to {target}, which none of the schemas given is for: it \
                 holds an object whose fields it doesn't know",
                types[from].file, types[from].name
            )),
        }
    }
    let mut files = match lang {
        Lang::Python => python::modules(&types, &ids, &groups(&types, &ids)),
        Lang::TypeScript => typescript::modules(&types, &ids),
    };
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Generated { files, warnings })
}

fn text(value: Option<&Value>) -> Option<&str> {
    match value {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// Every `x-link` under `value`, with the JSON Pointer of the schema it's in.
fn collect_links(value: &Value, at: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::Map(entries) => {
            for (k, v) in entries {
                let Value::String(k) = k else { continue };
                match v {
                    Value::String(target) if k == "x-link" => {
                        out.push((at.to_string(), target.clone()))
                    }
                    _ => collect_links(v, &child(at, k), out),
                }
            }
        }
        Value::Seq(items) => {
            for (i, v) in items.iter().enumerate() {
                collect_links(v, &child(at, &i.to_string()), out);
            }
        }
        _ => {}
    }
}

/// The groups of types that link to each other, directly or through others: the strongly
/// connected components of the link graph (Tarjan's algorithm), each in the order the types
/// were given.
fn groups(types: &[Type<'_>], ids: &BTreeMap<String, usize>) -> Vec<Vec<usize>> {
    struct Walk<'a, 'b> {
        types: &'a [Type<'b>],
        ids: &'a BTreeMap<String, usize>,
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        stack: Vec<usize>,
        on_stack: Vec<bool>,
        next: usize,
        out: Vec<Vec<usize>>,
    }
    impl Walk<'_, '_> {
        fn visit(&mut self, v: usize) {
            self.index[v] = Some(self.next);
            self.low[v] = self.next;
            self.next += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            for target in &self.types[v].links {
                let w = self.ids[target.as_str()];
                match self.index[w] {
                    None => {
                        self.visit(w);
                        self.low[v] = self.low[v].min(self.low[w]);
                    }
                    Some(i) if self.on_stack[w] => self.low[v] = self.low[v].min(i),
                    Some(_) => {}
                }
            }
            if Some(self.low[v]) == self.index[v] {
                let mut group = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    group.push(w);
                    if w == v {
                        break;
                    }
                }
                group.sort_unstable();
                self.out.push(group);
            }
        }
    }
    let n = types.len();
    let mut walk = Walk {
        types,
        ids,
        index: vec![None; n],
        low: vec![0; n],
        stack: Vec::new(),
        on_stack: vec![false; n],
        next: 0,
        out: Vec::new(),
    };
    for v in 0..n {
        if walk.index[v].is_none() {
            walk.visit(v);
        }
    }
    walk.out
}

const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// An ASCII identifier, in Python and in TypeScript, that's no Python keyword.
fn identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !PYTHON_KEYWORDS.contains(&s)
}

/// `s` as a string literal, in Python and in TypeScript.
fn string_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => write!(out, "\\x{:02x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The file name in `path`.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

mod python {
    use super::*;

    /// `GpsFix` as `gps_fix`: a type's module name.
    pub(super) fn snake(name: &str) -> String {
        let chars: Vec<char> = name.chars().collect();
        let mut out = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                let after_lower =
                    chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit();
                let ends_acronym = chars[i - 1].is_ascii_uppercase()
                    && chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
                if after_lower || ends_acronym {
                    out.push('_');
                }
            }
            out.push(c.to_ascii_lowercase());
        }
        out
    }

    /// `s` as the body of a `'''` string: what `read_schema_text` reads back as `s`.
    fn embedded(s: &str) -> String {
        s.replace('\\', "\\\\").replace('\'', "\\'")
    }

    fn docstring(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\\\"")
    }

    fn schema_constant(t: &Type<'_>) -> String {
        format!("_{}", snake(&t.name).to_ascii_uppercase())
    }

    /// `links={...}` for the types `t` links to outside its group, or nothing.
    fn links_argument(links: &[(&str, &str)]) -> String {
        if links.is_empty() {
            return String::new();
        }
        let mut out = String::from(", links={");
        for (id, name) in links {
            write!(out, "{}: {name}, ", string_literal(id)).unwrap();
        }
        out.truncate(out.len() - 2);
        out.push('}');
        out
    }

    fn header(about: &str) -> String {
        format!(
            "\"\"\"{}: regenerate it, don't edit it.\"\"\"\n\n",
            docstring(about)
        )
    }

    fn about(t: &Type<'_>) -> String {
        format!(
            "{}, built from {} by `synq schema generate`",
            t.name,
            file_name(t.file)
        )
    }

    pub(super) fn modules(
        types: &[Type<'_>],
        ids: &BTreeMap<String, usize>,
        groups: &[Vec<usize>],
    ) -> Vec<Output> {
        let mut out = Vec::new();
        for group in groups {
            // The types the group links to outside itself, which its module imports.
            let outside: BTreeSet<usize> = group
                .iter()
                .flat_map(|&m| types[m].links.iter().map(|id| ids[id.as_str()]))
                .filter(|i| !group.contains(i))
                .collect();
            let mut imports = String::new();
            for &i in &outside {
                writeln!(
                    imports,
                    "from .{} import {}",
                    snake(&types[i].name),
                    types[i].name
                )
                .unwrap();
            }
            if !imports.is_empty() {
                imports.push('\n');
            }
            let links: Vec<(&str, &str)> = outside
                .iter()
                .map(|&i| (types[i].id.as_str(), types[i].name.as_str()))
                .collect();
            if let [only] = group[..] {
                let t = &types[only];
                let constant = schema_constant(t);
                let contents = format!(
                    "{}from SpiriSynq.schema import class_from_schema, read_schema_text\n\n\
                     {imports}{constant} = read_schema_text('''{}''')\n\n\
                     {} = class_from_schema({constant}{})\n",
                    header(&about(t)),
                    embedded(t.text),
                    t.name,
                    links_argument(&links),
                );
                out.push(module(t, format!("{}.py", snake(&t.name)), contents));
            } else {
                let names: Vec<&str> = group.iter().map(|&m| types[m].name.as_str()).collect();
                let shared = format!(
                    "_linked_{}",
                    names.iter().map(|n| snake(n)).collect::<Vec<_>>().join("_")
                );
                let mut body = String::new();
                for &m in group {
                    write!(
                        body,
                        "{} = read_schema_text('''{}''')\n\n",
                        schema_constant(&types[m]),
                        embedded(types[m].text)
                    )
                    .unwrap();
                }
                let constants: Vec<String> =
                    group.iter().map(|&m| schema_constant(&types[m])).collect();
                writeln!(
                    body,
                    "_CLASSES = classes_from_schemas([{}]{})",
                    constants.join(", "),
                    links_argument(&links)
                )
                .unwrap();
                for (&m, constant) in group.iter().zip(&constants) {
                    writeln!(body, "{} = _CLASSES[{constant}[\"$id\"]]", types[m].name).unwrap();
                }
                let (last, rest) = names.split_last().expect("a group has types");
                let together = format!(
                    "{} and {last}, built together from their schemas by `synq schema generate`, \
                     as they link to each other",
                    rest.join(", ")
                );
                out.push(Output {
                    path: format!("{shared}.py"),
                    type_id: None,
                    contents: format!(
                        "{}from SpiriSynq.schema import classes_from_schemas, read_schema_text\n\n\
                         {imports}{body}",
                        header(&together)
                    ),
                });
                for &m in group {
                    let t = &types[m];
                    let contents = format!(
                        "{}from .{shared} import {}\n\n__all__ = [\"{}\"]\n",
                        header(&about(t)),
                        t.name,
                        t.name
                    );
                    out.push(module(t, format!("{}.py", snake(&t.name)), contents));
                }
            }
        }
        for t in types {
            out.push(module(
                t,
                format!("{}.pyi", snake(&t.name)),
                Stub::new(t, types, ids).render(),
            ));
        }
        out
    }

    fn module(t: &Type<'_>, path: String, contents: String) -> Output {
        Output {
            path,
            type_id: Some(t.id.clone()),
            contents,
        }
    }

    /// A struct or tagged primitive a stub declares, besides the type.
    enum Local {
        Struct { name: String, def: String },
        Primitive { name: String, base: &'static str },
    }

    /// A type's `.pyi` stub, as it's rendered.
    struct Stub<'a, 'b> {
        t: &'a Type<'b>,
        types: &'a [Type<'b>],
        ids: &'a BTreeMap<String, usize>,
        defs: &'b [(Value, Value)],
        locals: Vec<Local>,
        imported: BTreeSet<usize>,
        typing: BTreeSet<&'static str>,
        link: bool,
        iterator: bool,
    }

    impl<'a, 'b> Stub<'a, 'b> {
        fn new(t: &'a Type<'b>, types: &'a [Type<'b>], ids: &'a BTreeMap<String, usize>) -> Self {
            let defs = match get(t.root, "$defs") {
                Some(Value::Map(d)) => d.as_slice(),
                _ => &[],
            };
            Stub {
                t,
                types,
                ids,
                defs,
                locals: Vec::new(),
                imported: BTreeSet::new(),
                typing: BTreeSet::new(),
                link: false,
                iterator: false,
            }
        }

        fn any(&mut self) -> String {
            self.typing.insert("Any");
            "Any".into()
        }

        /// The Python type `s` describes, as `class_from_schema` reads it.
        fn hint(&mut self, s: &Value) -> String {
            let Value::Map(m) = s else { return self.any() };
            if m.is_empty() {
                return self.any();
            }
            if let Some(r) = text(get(m, "$ref")) {
                return self.reference(r);
            }
            if let Some(Value::Seq(members)) = get(m, "anyOf") {
                let members: Vec<String> = members.iter().map(|b| self.hint(b)).collect();
                return self.union(members);
            }
            if let Some(Value::Seq(members)) = get(m, "enum") {
                return self.literal(members);
            }
            if let Some(Value::Seq(kinds)) = get(m, "type") {
                let members = kinds
                    .iter()
                    .map(|k| match k {
                        Value::String(k) if k == "null" => "None".to_string(),
                        k => {
                            let mut one: Vec<(Value, Value)> = m.to_vec();
                            one.retain(|(key, _)| !matches!(key, Value::String(s) if s == "type"));
                            one.push((Value::String("type".into()), k.clone()));
                            self.hint(&Value::Map(one))
                        }
                    })
                    .collect();
                return self.union(members);
            }
            if let Some(target) = text(get(m, "x-link")) {
                if target == self.t.id {
                    return self.t.name.clone();
                }
                return match self.ids.get(target) {
                    Some(&i) => {
                        self.imported.insert(i);
                        self.types[i].name.clone()
                    }
                    None => {
                        self.link = true;
                        "Link".into()
                    }
                };
            }
            let tag = text(get(m, "x-yaml-tag"));
            if tag == Some("!Link") {
                self.link = true;
                return "Link".into();
            }
            let wants_bytes =
                tag == Some("!!binary") || text(get(m, "contentEncoding")) == Some("base64");
            match text(get(m, "type")) {
                Some("string") if wants_bytes => "bytes".into(),
                Some("string") => self.primitive("str", tag),
                Some("integer") => self.primitive("int", tag),
                Some("number") => self.primitive("float", tag),
                Some("boolean") => "bool".into(),
                Some("null") => "None".into(),
                Some("array") => {
                    if matches!(get(m, "maxItems"), Some(Value::Int(0))) {
                        return "tuple[()]".into();
                    }
                    if let Some(Value::Seq(items)) = get(m, "prefixItems") {
                        let items: Vec<String> = items.iter().map(|i| self.hint(i)).collect();
                        return format!("tuple[{}]", items.join(", "));
                    }
                    let item = match get(m, "items") {
                        Some(i) => self.hint(i),
                        None => self.any(),
                    };
                    let unique = matches!(get(m, "uniqueItems"), Some(Value::Bool(true)));
                    format!("{}[{item}]", if unique { "set" } else { "list" })
                }
                Some("object") => {
                    let key = if text(get(m, "x-key-type")) == Some("integer") {
                        "int"
                    } else {
                        "str"
                    };
                    let value = match get(m, "additionalProperties") {
                        Some(v) => self.hint(v),
                        None => self.any(),
                    };
                    format!("dict[{key}, {value}]")
                }
                _ => self.any(),
            }
        }

        fn union(&mut self, members: Vec<String>) -> String {
            let mut unique: Vec<String> = Vec::new();
            for m in members {
                if !unique.contains(&m) {
                    unique.push(m);
                }
            }
            if unique.iter().any(|m| m == "Any") {
                return "Any".into();
            }
            unique.join(" | ")
        }

        fn literal(&mut self, members: &[Value]) -> String {
            let mut parts = Vec::new();
            for m in members {
                parts.push(match m {
                    Value::String(s) => string_literal(s),
                    Value::Int(i) => i.to_string(),
                    Value::Bool(b) => if *b { "True" } else { "False" }.into(),
                    Value::Null => "None".into(),
                    _ => return self.any(),
                });
            }
            self.typing.insert("Literal");
            format!("Literal[{}]", parts.join(", "))
        }

        fn primitive(&mut self, base: &'static str, tag: Option<&str>) -> String {
            let local = tag
                .filter(|t| !t.starts_with("!!"))
                .and_then(|t| t.strip_prefix('!'))
                .filter(|n| identifier(n));
            let Some(name) = local else { return base.into() };
            let known = self
                .locals
                .iter()
                .any(|l| matches!(l, Local::Primitive { name: n, .. } if n == name));
            if !known {
                self.locals.push(Local::Primitive {
                    name: name.into(),
                    base,
                });
            }
            name.into()
        }

        fn reference(&mut self, r: &str) -> String {
            if r == DIALECT {
                return format!("dict[str, {}]", self.any());
            }
            let Some(def) = r.strip_prefix("#/$defs/") else { return self.any() };
            let Some(Value::Map(entry)) = get(self.defs, def) else { return self.any() };
            if get(entry, "required").is_some() && get(entry, "x-yaml-tag").is_none() {
                return format!("dict[str, {}]", self.any()); // a TypedDict: a mapping on the wire
            }
            let tag = text(get(entry, "x-yaml-tag")).and_then(|t| t.strip_prefix('!'));
            let name = [text(get(entry, "title")), Some(def), tag]
                .into_iter()
                .flatten()
                .find(|n| identifier(n))
                .unwrap_or("Struct")
                .to_string();
            let known = self
                .locals
                .iter()
                .any(|l| matches!(l, Local::Struct { def: d, .. } if d == def));
            if !known {
                self.locals.push(Local::Struct {
                    name: name.clone(),
                    def: def.into(),
                });
            }
            name
        }

        /// `name: hint = ...` for each field in `properties`, indented.
        fn fields(&mut self, properties: Option<&Value>, out: &mut String) {
            let Some(Value::Map(props)) = properties else { return };
            for (key, entry) in props {
                let Value::String(key) = key else { continue };
                let name = key.strip_prefix('@').unwrap_or(key);
                if identifier(name) {
                    let hint = self.hint(entry);
                    writeln!(out, "    {name}: {hint} = ...").unwrap();
                }
            }
        }

        /// `(self, *, a: int, b: str = ...) -> R` for a parameters schema and a result.
        fn signature(
            &mut self,
            params: Option<&Value>,
            returns: Option<&Value>,
            generator: bool,
        ) -> String {
            let mut out = String::from("(self");
            if let Some(Value::Map(p)) = params {
                let required: Vec<&str> = match get(p, "required") {
                    Some(Value::Seq(r)) => r.iter().filter_map(|v| text(Some(v))).collect(),
                    _ => Vec::new(),
                };
                if let Some(Value::Map(props)) = get(p, "properties") {
                    let mut star = false;
                    for (name, entry) in props {
                        let Value::String(name) = name else { continue };
                        if !star {
                            out.push_str(", *");
                            star = true;
                        }
                        let hint = self.hint(entry);
                        let default = if required.contains(&name.as_str()) {
                            ""
                        } else {
                            " = ..."
                        };
                        write!(out, ", {name}: {hint}{default}").unwrap();
                    }
                }
            }
            let result = match returns {
                Some(r) => self.hint(r),
                None => self.any(),
            };
            if generator {
                self.iterator = true;
                write!(out, ") -> Iterator[{result}]").unwrap();
            } else {
                write!(out, ") -> {result}").unwrap();
            }
            out
        }

        fn render(mut self) -> String {
            let root = self.t.root;
            let mut class = String::new();
            writeln!(class, "@dataclass\nclass {}(SyncableObject):", self.t.name).unwrap();
            if let Some(doc) = text(get(root, "description")) {
                writeln!(class, "    \"\"\"{}\"\"\"\n", docstring(doc)).unwrap();
            }
            self.fields(get(root, "properties"), &mut class);
            let mut remote = false;
            if let Some(Value::Map(methods)) = get(root, "x-remote-methods") {
                for (name, entry) in methods {
                    let (Value::String(name), Value::Map(e)) = (name, entry) else { continue };
                    let generator = matches!(get(e, "x-generator"), Some(Value::Bool(true)));
                    let sig = self.signature(get(e, "parameters"), get(e, "returns"), generator);
                    write!(class, "\n    @remote_method\n    def {name}{sig}: ...\n").unwrap();
                    remote = true;
                }
            }
            if let Some(Value::Map(code)) = get(root, "x-wasm") {
                for (name, entry) in code {
                    let (Value::String(name), Value::Map(e)) = (name, entry) else { continue };
                    match text(get(e, "role")) {
                        Some("property") => {
                            let result = match get(e, "returns") {
                                Some(r) => self.hint(r),
                                None => self.any(),
                            };
                            write!(
                                class,
                                "\n    @property\n    def {name}(self) -> {result}: ...\n"
                            )
                            .unwrap();
                        }
                        Some("method") => {
                            let sig = self.signature(get(e, "params"), get(e, "returns"), false);
                            write!(class, "\n    def {name}{sig}: ...\n").unwrap();
                        }
                        _ => {}
                    }
                }
            }
            // Structs can name more structs: render until none is new.
            let mut locals = String::new();
            let mut done = 0;
            let mut sub_synced = false;
            while done < self.locals.len() {
                let rendered = match &self.locals[done] {
                    Local::Primitive { name, base } => {
                        format!("class {name}({base}):\n    yaml_tag: str\n")
                    }
                    Local::Struct { name, def } => {
                        let (name, def) = (name.clone(), def.clone());
                        let Some(Value::Map(entry)) = get(self.defs, &def) else { unreachable!() };
                        let synced = text(get(entry, "x-sync")) == Some("fields");
                        sub_synced |= synced;
                        let base = if synced { "(SubSyncableDataclass)" } else { "" };
                        let mut body = String::new();
                        self.fields(get(entry, "properties"), &mut body);
                        if body.is_empty() {
                            body.push_str("    pass\n");
                        }
                        format!("@dataclass\nclass {name}{base}:\n{body}")
                    }
                };
                locals.push_str(&rendered);
                locals.push_str("\n\n");
                done += 1;
            }
            let mut head = header(&about(self.t));
            if self.iterator {
                head.push_str("from collections.abc import Iterator\n");
            }
            head.push_str("from dataclasses import dataclass\n");
            if !self.typing.is_empty() {
                let names: Vec<&str> = self.typing.iter().copied().collect();
                writeln!(head, "from typing import {}", names.join(", ")).unwrap();
            }
            head.push('\n');
            if self.link {
                head.push_str("from SpiriSynq.link import Link\n");
            }
            if remote {
                head.push_str("from SpiriSynq.remote_callables import remote_method\n");
            }
            let bases = if sub_synced {
                "SubSyncableDataclass, SyncableObject"
            } else {
                "SyncableObject"
            };
            writeln!(head, "from SpiriSynq.syncable_objects import {bases}").unwrap();
            if !self.imported.is_empty() {
                head.push('\n');
                for &i in &self.imported {
                    let t = &self.types[i];
                    writeln!(head, "from .{} import {}", snake(&t.name), t.name).unwrap();
                }
            }
            format!("{head}\n\n{locals}{class}")
        }
    }
}

mod typescript {
    use super::*;

    pub(super) fn modules(types: &[Type<'_>], ids: &BTreeMap<String, usize>) -> Vec<Output> {
        let mut out = Vec::new();
        for t in types {
            let mut imports = String::new();
            let mut links = String::new();
            for id in &t.links {
                let other = &types[ids[id.as_str()]];
                // The extension is part of the specifier: a module read by Node's ESM, or by
                // `--moduleResolution nodenext`, resolves nothing without it.
                writeln!(
                    imports,
                    "import {{ {} }} from \"./{}.js\";",
                    other.name, other.name
                )
                .unwrap();
                writeln!(links, "    {}: () => {},", string_literal(id), other.name).unwrap();
            }
            let build = if links.is_empty() {
                "synq.fromSchema(schema)".to_string()
            } else {
                format!("synq.fromSchema(schema, {{\n  links: {{\n{links}  }},\n}})")
            };
            let contents = format!(
                "// {}, built from {} by `schema generate`: regenerate it, don't edit it.\n\
                 import {{ synq }} from \"spirisynq\";\n{imports}\n\
                 export const schema = {} as const;\n\nexport const {} = {build};\n",
                t.name,
                file_name(t.file),
                t.text.trim_end(),
                t.name,
            );
            out.push(Output {
                path: format!("{}.ts", t.name),
                type_id: Some(t.id.clone()),
                contents,
            });
        }
        out
    }
}
