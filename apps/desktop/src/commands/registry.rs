//! The command registry itself (#32), independent of what the commands do:
//! specs with typed JSON parameters, enabled predicates, handlers, and the
//! key bindings that resolve a key press to a command.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value, json};

/// The type and range of one parameter.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Bool,
    Integer {
        min: i64,
        max: i64,
    },
    Number {
        min: f64,
        max: f64,
    },
    /// One of these strings.
    Choice(Vec<String>),
    Text,
    /// An array of strings (photo ids, say).
    TextList,
    /// A JSON object, checked by the command (a smart collection's rules).
    Object,
}

impl ParamKind {
    pub fn choice(values: &[&str]) -> Self {
        Self::Choice(values.iter().map(|value| (*value).to_owned()).collect())
    }

    fn check(&self, value: &Value) -> Result<(), String> {
        let fits = match self {
            Self::Bool => value.is_boolean(),
            Self::Integer { min, max } => {
                value.as_i64().is_some_and(|v| (*min..=*max).contains(&v))
            }
            Self::Number { min, max } => value
                .as_f64()
                .is_some_and(|v| v.is_finite() && (*min..=*max).contains(&v)),
            Self::Choice(values) => value
                .as_str()
                .is_some_and(|v| values.iter().any(|candidate| candidate == v)),
            Self::Text => value.is_string(),
            Self::TextList => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            Self::Object => value.is_object(),
        };
        if fits {
            Ok(())
        } else {
            Err(format!("expected {}, got {value}", self.describe()))
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Bool => "a boolean".to_owned(),
            Self::Integer { min, max } => format!("an integer in {min}..={max}"),
            Self::Number { min, max } => format!("a number in {min}..={max}"),
            Self::Choice(values) => format!("one of {}", values.join(", ")),
            Self::Text => "a string".to_owned(),
            Self::TextList => "an array of strings".to_owned(),
            Self::Object => "an object".to_owned(),
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::Bool => json!({ "type": "bool" }),
            Self::Integer { min, max } => json!({ "type": "integer", "min": min, "max": max }),
            Self::Number { min, max } => json!({ "type": "number", "min": min, "max": max }),
            Self::Choice(values) => json!({ "type": "choice", "values": values }),
            Self::Text => json!({ "type": "string" }),
            Self::TextList => json!({ "type": "string_list" }),
            Self::Object => json!({ "type": "object" }),
        }
    }
}

/// One named parameter of a command.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamSpec {
    pub name: String,
    pub kind: ParamKind,
    pub required: bool,
    pub doc: String,
}

impl ParamSpec {
    pub fn required(name: impl Into<String>, kind: ParamKind, doc: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind,
            required: true,
            doc: doc.into(),
        }
    }

    pub fn optional(name: impl Into<String>, kind: ParamKind, doc: impl Into<String>) -> Self {
        Self {
            required: false,
            ..Self::required(name, kind, doc)
        }
    }
}

/// What a command is, for menus, help and introspection.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandSpec {
    /// Stable, dotted id: `group.action`.
    pub id: &'static str,
    pub label: String,
    pub doc: String,
    /// Where it sits in the menu bar, e.g. "Photo > Rating".
    pub menu: Option<&'static str>,
    pub params: Vec<ParamSpec>,
}

impl CommandSpec {
    pub fn new(id: &'static str, label: impl Into<String>, doc: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            doc: doc.into(),
            menu: None,
            params: Vec::new(),
        }
    }

    pub fn menu(mut self, menu: &'static str) -> Self {
        self.menu = Some(menu);
        self
    }

    pub fn param(mut self, param: ParamSpec) -> Self {
        self.params.push(param);
        self
    }

    pub fn params(mut self, params: impl IntoIterator<Item = ParamSpec>) -> Self {
        self.params.extend(params);
        self
    }

    /// Checks `params` against the spec: an object (or null) with only
    /// known names, every required one, and values of the declared kind.
    pub(super) fn validate(&self, params: &Value) -> Result<Params, String> {
        let map = match params {
            Value::Null => Map::new(),
            Value::Object(map) => map.clone(),
            other => return Err(format!("params must be a JSON object, got {other}")),
        };
        for name in map.keys() {
            if !self.params.iter().any(|param| &param.name == name) {
                return Err(format!("unknown parameter `{name}`"));
            }
        }
        for param in &self.params {
            match map.get(&param.name) {
                None | Some(Value::Null) if param.required => {
                    return Err(format!("missing parameter `{}`", param.name));
                }
                None | Some(Value::Null) => {}
                Some(value) => param
                    .kind
                    .check(value)
                    .map_err(|reason| format!("parameter `{}`: {reason}", param.name))?,
            }
        }
        Ok(Params(map))
    }
}

/// Validated parameters, read by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params(Map<String, Value>);

impl Params {
    /// Unvalidated parameters, for tests.
    pub fn from_object(value: Value) -> Self {
        match value {
            Value::Object(map) => Self(map),
            _ => Self::default(),
        }
    }

    pub fn bool(&self, name: &str) -> Option<bool> {
        self.0.get(name).and_then(Value::as_bool)
    }

    pub fn integer(&self, name: &str) -> Option<i64> {
        self.0.get(name).and_then(Value::as_i64)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.0.get(name).and_then(Value::as_f64)
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(Value::as_str)
    }

    /// A list of strings.
    pub fn texts(&self, name: &str) -> Option<Vec<&str>> {
        self.0
            .get(name)
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect())
    }

    /// A parameter as given (an object's, say).
    pub fn value(&self, name: &str) -> Option<&Value> {
        self.0.get(name).filter(|value| !value.is_null())
    }

    /// Whether `name` was given as an explicit JSON `null` (which otherwise
    /// reads as absent), e.g. `develop.lut.set {"id": null}`.
    pub fn is_null(&self, name: &str) -> bool {
        self.0.get(name).is_some_and(Value::is_null)
    }

    /// Every number-valued parameter, in name order.
    pub fn numbers(&self) -> impl Iterator<Item = (&str, f64)> {
        self.0
            .iter()
            .filter_map(|(name, value)| Some((name.as_str(), value.as_f64()?)))
    }
}

/// Why a command did not run (or failed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    Unknown(String),
    Disabled(String),
    InvalidParams { command: String, reason: String },
    Failed { command: String, reason: String },
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(id) => write!(formatter, "unknown command `{id}`"),
            Self::Disabled(id) => write!(formatter, "command `{id}` is disabled"),
            Self::InvalidParams { command, reason } => write!(formatter, "{command}: {reason}"),
            Self::Failed { command, reason } => write!(formatter, "{command} failed: {reason}"),
        }
    }
}

impl std::error::Error for CommandError {}

/// How Shift affects a key binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    /// The binding fires with or without Shift.
    Ignored,
    /// The binding fires either way and passes Shift as this boolean
    /// parameter.
    Param(&'static str),
    /// The binding fires only with Shift held.
    Held,
}

/// A key in a scope that runs a command. Keys are single characters
/// (letters match either case) or names: Escape, Return, Tab, Backtab,
/// Left, Right, Up, Down, Home, End, PageUp, PageDown, Backspace, Delete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    pub scope: &'static str,
    pub key: &'static str,
    pub shift: Shift,
    pub command: &'static str,
    /// A JSON object, or "" for none.
    pub params: &'static str,
}

impl KeyBinding {
    fn matches(&self, text: &str, shift: bool) -> bool {
        if self.shift == Shift::Held && !shift {
            return false;
        }
        let mut chars = self.key.chars();
        if let (Some(key), None) = (chars.next(), chars.next()) {
            let mut typed = text.chars();
            return matches!(
                (typed.next(), typed.next()),
                (Some(typed), None) if typed.eq_ignore_ascii_case(&key)
            );
        }
        named_key_texts(self.key).iter().any(|named| named == text)
    }

    fn params(&self, shift: bool) -> Value {
        let mut params = if self.params.is_empty() {
            Value::Object(Map::new())
        } else {
            serde_json::from_str(self.params).expect("key binding params are a JSON object")
        };
        if let (Shift::Param(name), Value::Object(map)) = (self.shift, &mut params) {
            map.insert(name.to_owned(), Value::Bool(shift));
        }
        params
    }

    fn to_json(self) -> Value {
        let mut binding = json!({ "scope": self.scope, "key": self.key });
        if !self.params.is_empty() {
            binding["params"] = serde_json::from_str(self.params).unwrap_or(Value::Null);
        }
        match self.shift {
            Shift::Param(name) => binding["shift"] = Value::String(name.to_owned()),
            Shift::Held => binding["shift"] = Value::Bool(true),
            Shift::Ignored => {}
        }
        binding
    }
}

/// The Slint key texts for a key name.
fn named_key_texts(name: &str) -> Vec<slint::SharedString> {
    use slint::platform::Key;
    let key = match name {
        "Escape" => Key::Escape,
        "Return" => return vec![Key::Return.into(), "\r".into()],
        "Space" => Key::Space,
        "Tab" => Key::Tab,
        "Backtab" => Key::Backtab,
        "Left" => Key::LeftArrow,
        "Right" => Key::RightArrow,
        "Up" => Key::UpArrow,
        "Down" => Key::DownArrow,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        _ => return Vec::new(),
    };
    vec![key.into()]
}

type Handler = dyn Fn(&Registry, &Params) -> Result<(), String>;

struct Entry {
    spec: CommandSpec,
    enabled: Rc<dyn Fn() -> bool>,
    run: Rc<Handler>,
}

/// The registered commands and the key bindings over them. Handlers run
/// on the UI thread; a handler may run further commands.
pub struct Registry {
    entries: RefCell<Vec<Rc<Entry>>>,
    bindings: Vec<KeyBinding>,
    /// Called after each registration (the UI re-evaluates `enabled`).
    on_register: RefCell<Option<Box<dyn Fn()>>>,
    catalog_writing: Arc<AtomicBool>,
}

impl Registry {
    pub fn new(bindings: &[KeyBinding]) -> Self {
        Self {
            entries: RefCell::new(Vec::new()),
            bindings: bindings.to_vec(),
            on_register: RefCell::new(None),
            catalog_writing: Arc::default(),
        }
    }

    /// Adds a command. Registering an id again replaces it, as setting a
    /// Slint callback again does (a controller installed anew).
    pub fn register(
        &self,
        spec: CommandSpec,
        enabled: impl Fn() -> bool + 'static,
        run: impl Fn(&Registry, &Params) -> Result<(), String> + 'static,
    ) {
        let entry = Rc::new(Entry {
            spec,
            enabled: Rc::new(enabled),
            run: Rc::new(run),
        });
        let mut entries = self.entries.borrow_mut();
        match entries.iter_mut().find(|old| old.spec.id == entry.spec.id) {
            Some(old) => *old = entry,
            None => entries.push(entry),
        }
        drop(entries);
        if let Some(listener) = self.on_register.borrow().as_ref() {
            listener();
        }
    }

    /// Replaces the kind of `id`'s parameter `param`, e.g. a choice whose
    /// values change while the app runs. Returns whether there was one.
    pub fn set_param_kind(&self, id: &str, param: &str, kind: ParamKind) -> bool {
        let mut entries = self.entries.borrow_mut();
        let Some(entry) = entries.iter_mut().find(|entry| entry.spec.id == id) else {
            return false;
        };
        let mut spec = entry.spec.clone();
        let Some(slot) = spec.params.iter_mut().find(|spec| spec.name == param) else {
            return false;
        };
        slot.kind = kind;
        *entry = Rc::new(Entry {
            spec,
            enabled: Rc::clone(&entry.enabled),
            run: Rc::clone(&entry.run),
        });
        true
    }

    /// Calls `listener` after every later registration.
    pub fn on_register(&self, listener: impl Fn() + 'static) {
        *self.on_register.borrow_mut() = Some(Box::new(listener));
    }

    fn entry(&self, id: &str) -> Option<Rc<Entry>> {
        self.entries
            .borrow()
            .iter()
            .find(|entry| entry.spec.id == id)
            .cloned()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.entry(id).is_some()
    }

    pub fn catalog_writing(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.catalog_writing)
    }

    fn paused(&self, id: &str) -> bool {
        self.catalog_writing.load(Ordering::Acquire) && super::writes_catalog(id)
    }

    /// Whether `id` is registered and enabled now.
    pub fn is_enabled(&self, id: &str) -> bool {
        !self.paused(id) && self.entry(id).is_some_and(|entry| (entry.enabled)())
    }

    /// Runs `id` with `params` (a JSON object, or null for none) if it is
    /// enabled and the parameters fit its spec.
    pub fn execute(&self, id: &str, params: &Value) -> Result<(), CommandError> {
        let entry = self
            .entry(id)
            .ok_or_else(|| CommandError::Unknown(id.to_owned()))?;
        let params = entry
            .spec
            .validate(params)
            .map_err(|reason| CommandError::InvalidParams {
                command: id.to_owned(),
                reason,
            })?;
        if self.paused(id) || !(entry.enabled)() {
            return Err(CommandError::Disabled(id.to_owned()));
        }
        (entry.run)(self, &params).map_err(|reason| CommandError::Failed {
            command: id.to_owned(),
            reason,
        })
    }

    /// A key press in `scope`: runs the first binding for it whose command
    /// is registered and enabled. Returns that command's id and result, or
    /// `None` when no binding took the key.
    pub fn key(
        &self,
        scope: &str,
        text: &str,
        shift: bool,
    ) -> Option<(&'static str, Result<(), CommandError>)> {
        let binding = self.bindings.iter().find(|binding| {
            binding.scope == scope
                && binding.matches(text, shift)
                && self.is_enabled(binding.command)
        })?;
        Some((
            binding.command,
            self.execute(binding.command, &binding.params(shift)),
        ))
    }

    pub fn bindings(&self) -> &[KeyBinding] {
        &self.bindings
    }

    /// Every command as JSON: id, label, doc, menu, shortcuts, parameters
    /// and whether it is enabled now.
    pub fn describe(&self) -> Value {
        let entries: Vec<Rc<Entry>> = self.entries.borrow().clone();
        let commands: Vec<Value> = entries
            .iter()
            .map(|entry| {
                let spec = &entry.spec;
                let params: Vec<Value> = spec
                    .params
                    .iter()
                    .map(|param| {
                        let mut value = param.kind.to_json();
                        value["name"] = Value::String(param.name.clone());
                        value["required"] = Value::Bool(param.required);
                        value["doc"] = Value::String(param.doc.clone());
                        value
                    })
                    .collect();
                let keys: Vec<Value> = self
                    .bindings
                    .iter()
                    .filter(|binding| binding.command == spec.id)
                    .map(|binding| binding.to_json())
                    .collect();
                json!({
                    "id": spec.id,
                    "label": spec.label,
                    "doc": spec.doc,
                    "menu": spec.menu,
                    "keys": keys,
                    "params": params,
                    "enabled": self.is_enabled(spec.id),
                })
            })
            .collect();
        Value::Array(commands)
    }

    /// Checks a binding's parameters against its command.
    pub fn check_binding(&self, binding: &KeyBinding) -> Result<(), String> {
        let entry = self
            .entry(binding.command)
            .ok_or_else(|| format!("unknown command `{}`", binding.command))?;
        entry.spec.validate(&binding.params(false)).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const BINDINGS: &[KeyBinding] = &[
        KeyBinding {
            scope: "grid",
            key: "P",
            shift: Shift::Param("advance"),
            command: "cull.flag",
            params: r#"{"flag":"pick"}"#,
        },
        KeyBinding {
            scope: "grid",
            key: "Escape",
            shift: Shift::Ignored,
            command: "first",
            params: "",
        },
        KeyBinding {
            scope: "grid",
            key: "Escape",
            shift: Shift::Ignored,
            command: "second",
            params: "",
        },
    ];

    fn flag_spec() -> CommandSpec {
        CommandSpec::new("cull.flag", "Flag", "Sets the flag.")
            .param(ParamSpec::required(
                "flag",
                ParamKind::choice(&["pick", "reject", "none"]),
                "The flag.",
            ))
            .param(ParamSpec::optional("advance", ParamKind::Bool, "Move on."))
    }

    #[test]
    fn validates_params_against_the_spec() {
        let registry = Registry::new(&[]);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        registry.register(
            flag_spec(),
            || true,
            move |_, params| {
                log.borrow_mut().push((
                    params.text("flag").unwrap_or_default().to_owned(),
                    params.bool("advance").unwrap_or(false),
                ));
                Ok(())
            },
        );
        registry
            .execute("cull.flag", &json!({ "flag": "pick" }))
            .expect("runs");
        registry
            .execute("cull.flag", &json!({ "flag": "reject", "advance": true }))
            .expect("runs");
        let error = |params: Value| registry.execute("cull.flag", &params).unwrap_err();
        let invalid = |error: CommandError| matches!(error, CommandError::InvalidParams { .. });
        assert!(invalid(error(Value::Null)));
        assert!(invalid(error(json!({ "flag": "maybe" }))));
        assert!(invalid(error(json!({ "flag": "pick", "extra": 1 }))));
        assert!(invalid(error(json!([1]))));
        assert_eq!(
            registry.execute("nope", &Value::Null),
            Err(CommandError::Unknown("nope".to_owned()))
        );
        assert_eq!(
            *seen.borrow(),
            [("pick".to_owned(), false), ("reject".to_owned(), true)]
        );
    }

    #[test]
    fn numbers_are_range_checked_and_disabled_commands_refuse() {
        let registry = Registry::new(&[]);
        let enabled = Rc::new(Cell::new(false));
        let gate = Rc::clone(&enabled);
        registry.register(
            CommandSpec::new("develop.set", "Set", "").param(ParamSpec::optional(
                "exposure",
                ParamKind::Number {
                    min: -5.0,
                    max: 5.0,
                },
                "EV",
            )),
            move || gate.get(),
            |_, _| Ok(()),
        );
        assert_eq!(
            registry.execute("develop.set", &json!({ "exposure": 1.0 })),
            Err(CommandError::Disabled("develop.set".to_owned()))
        );
        enabled.set(true);
        assert!(
            registry
                .execute("develop.set", &json!({ "exposure": 1.0 }))
                .is_ok()
        );
        assert!(
            registry
                .execute("develop.set", &json!({ "exposure": 9.0 }))
                .is_err()
        );
        assert!(
            registry
                .execute("develop.set", &json!({ "exposure": "1" }))
                .is_err()
        );
    }

    #[test]
    fn keys_resolve_in_order_skipping_disabled_and_missing_commands() {
        let registry = Registry::new(BINDINGS);
        let ran = Rc::new(RefCell::new(Vec::new()));
        let first_enabled = Rc::new(Cell::new(true));
        let (log, gate) = (Rc::clone(&ran), Rc::clone(&first_enabled));
        registry.register(
            CommandSpec::new("first", "First", ""),
            move || gate.get(),
            move |_, _| {
                log.borrow_mut().push("first");
                Ok(())
            },
        );
        let log = Rc::clone(&ran);
        registry.register(
            CommandSpec::new("second", "Second", ""),
            || true,
            move |_, _| {
                log.borrow_mut().push("second");
                Ok(())
            },
        );
        let escape = slint::SharedString::from(slint::platform::Key::Escape);
        let ran_key = |text: &str| registry.key("grid", text, false).map(|(id, _)| id);
        assert_eq!(ran_key(&escape), Some("first"));
        first_enabled.set(false);
        assert_eq!(ran_key(&escape), Some("second"));
        assert!(registry.key("develop", &escape, false).is_none());
        // `cull.flag` is bound but not registered.
        assert!(ran_key("p").is_none());
        assert_eq!(*ran.borrow(), ["first", "second"]);
    }

    #[test]
    fn shift_becomes_a_parameter_and_letters_ignore_case() {
        let registry = Registry::new(BINDINGS);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        registry.register(
            flag_spec(),
            || true,
            move |_, params| {
                log.borrow_mut().push(params.bool("advance"));
                Ok(())
            },
        );
        assert!(registry.key("grid", "p", false).is_some());
        assert!(registry.key("grid", "P", true).is_some());
        assert!(registry.key("grid", "pp", false).is_none());
        assert_eq!(*seen.borrow(), [Some(false), Some(true)]);
        let described = registry.describe();
        assert_eq!(described[0]["id"], "cull.flag");
        assert_eq!(described[0]["keys"][0]["shift"], "advance");
        assert_eq!(
            described[0]["params"][0]["values"],
            json!(["pick", "reject", "none"])
        );
        assert_eq!(described[0]["enabled"], true);
    }

    #[test]
    fn a_parameter_kind_can_change_after_registration() {
        let registry = Registry::new(&[]);
        let ran = Rc::new(Cell::new(0));
        let count = Rc::clone(&ran);
        registry.register(
            CommandSpec::new("crop.preset", "Aspect", "").param(ParamSpec::required(
                "preset",
                ParamKind::choice(&["1:1"]),
                "Aspect.",
            )),
            || true,
            move |_, _| {
                count.set(count.get() + 1);
                Ok(())
            },
        );
        let run = |preset: &str| registry.execute("crop.preset", &json!({ "preset": preset }));
        assert!(run("12:5").is_err());
        assert!(registry.set_param_kind(
            "crop.preset",
            "preset",
            ParamKind::choice(&["1:1", "12:5"])
        ));
        assert!(run("12:5").is_ok() && run("1:1").is_ok());
        assert_eq!(ran.get(), 2, "the handler is kept");
        assert_eq!(
            registry.describe()[0]["params"][0]["values"],
            json!(["1:1", "12:5"])
        );
        assert!(!registry.set_param_kind("crop.preset", "nope", ParamKind::Text));
        assert!(!registry.set_param_kind("nope", "preset", ParamKind::Text));
    }

    #[test]
    fn a_handler_can_run_another_command() {
        let registry = Registry::new(&[]);
        let ran = Rc::new(Cell::new(0));
        let count = Rc::clone(&ran);
        registry.register(
            CommandSpec::new("inner", "Inner", ""),
            || true,
            move |_, _| {
                count.set(count.get() + 1);
                Ok(())
            },
        );
        registry.register(
            CommandSpec::new("outer", "Outer", ""),
            || true,
            |registry, _| {
                registry
                    .execute("inner", &Value::Null)
                    .map_err(|error| error.to_string())
            },
        );
        registry.execute("outer", &Value::Null).expect("runs");
        assert_eq!(ran.get(), 1);
        // Registering again replaces the command.
        registry.register(
            CommandSpec::new("inner", "Inner", ""),
            || false,
            |_, _| Ok(()),
        );
        assert_eq!(registry.describe().as_array().map(Vec::len), Some(2));
        assert!(!registry.is_enabled("inner"));
    }
}
