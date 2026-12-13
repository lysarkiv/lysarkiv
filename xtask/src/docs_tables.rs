//! Markdown tables sourced from the desktop's menus and control methods.

use std::error::Error;
use std::fs;
use std::path::Path;

#[path = "../../apps/desktop/src/control/methods.rs"]
mod methods;

const START: &str = "<!-- BEGIN GENERATED TABLE -->\n";
const END: &str = "<!-- END GENERATED TABLE -->";

pub fn run(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let check = match args.next().as_deref() {
        None => false,
        Some("--check") if args.next().is_none() => true,
        _ => return Err("usage: cargo xtask docs-tables [--check]".into()),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask is not inside the workspace")?;
    let menu = fs::read_to_string(root.join("crates/desktop-ui/ui/app-window.slint"))?;
    let develop = fs::read_to_string(root.join("apps/desktop/src/commands/develop.rs"))?;
    let library = fs::read_to_string(root.join("apps/desktop/src/commands/library.rs"))?;
    let tables = [
        (
            "docs/guide/menus.md",
            menu_table(&menu, &[&develop, &library])?,
        ),
        ("docs/tech/control-channel.md", method_table()),
    ];
    for (file, table) in tables {
        let path = root.join(file);
        let doc = fs::read_to_string(&path)?;
        let (intro, rest) = doc
            .split_once(START)
            .ok_or_else(|| format!("{file}: missing start of generated table"))?;
        let (old, outro) = rest
            .split_once(END)
            .ok_or_else(|| format!("{file}: missing end of generated table"))?;
        if old != table {
            if check {
                return Err(format!("{file}: stale table; run `cargo xtask docs-tables`").into());
            }
            fs::write(&path, format!("{intro}{START}{table}{END}{outro}"))?;
        }
    }
    Ok(())
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

fn method_table() -> String {
    let rows = methods::METHODS
        .iter()
        .map(|(name, description)| format!("| `{name}` | {} |\n", cell(description)));
    ["| Method | Description |\n|---|---|\n".to_owned()]
        .into_iter()
        .chain(rows)
        .collect()
}

fn menu_table(slint: &str, commands: &[&str]) -> Result<String, Box<dyn Error>> {
    // The MenuBar is also the registry linking menu actions to commands.
    // Read the top-level titles in its existing order; submenu contents can
    // depend on the catalog (export profiles and presets).
    let (_, menus) = slint
        .split_once("    MenuBar {")
        .ok_or("app-window.slint has no MenuBar")?;
    let (menus, _) = menus
        .split_once("\n    }\n")
        .ok_or("app-window.slint has no end to its MenuBar")?;
    let mut table = String::from("| Menu | Items |\n|---|---|\n");
    for menu in menus.split("\n        Menu {\n").skip(1) {
        let title = title(menu, "            title: ")
            .and_then(menu_label)
            .ok_or("menu has no literal title")?;
        let mut items = Vec::new();
        let lines: Vec<_> = menu.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !matches!(*line, "            MenuItem {" | "            Menu {") {
                continue;
            }
            let mut item = lines[i + 1..]
                .iter()
                .take_while(|line| **line != "            }");
            let expression = item
                .find_map(|line| line.strip_prefix("                title: "))
                .ok_or_else(|| format!("{title}: menu item has no title"))?;
            let label = if let Some(label) = menu_label(expression) {
                label
            } else {
                let command = item
                    .find_map(|line| line.split_once("Commands.run(\""))
                    .and_then(|(_, command)| command.split('"').next());
                command
                    .and_then(|id| command_label(commands, id))
                    .ok_or_else(|| format!("{title}: undocumented dynamic title `{expression}`"))?
            };
            items.push(cell(label));
        }
        if items.is_empty() {
            return Err(format!("{title}: no menu items found").into());
        }
        table.push_str(&format!("| **{}** | {} |\n", cell(title), items.join(", ")));
    }
    if table.lines().count() == 2 {
        return Err("no menu definitions found in MenuBar".into());
    }
    Ok(table)
}

// Undo and redo take their titles from the current history step. Use the
// command's label to describe the menu entry without a history step.
fn command_label<'a>(sources: &[&'a str], id: &str) -> Option<&'a str> {
    sources
        .iter()
        .flat_map(|source| source.split("CommandSpec::new(").skip(1))
        .find_map(|arguments| {
            let arguments = arguments.trim_start().strip_prefix('"')?;
            let (command, label) = arguments.split_once('"')?;
            if command != id {
                return None;
            }
            label
                .trim_start()
                .strip_prefix(',')?
                .trim_start()
                .strip_prefix('"')?
                .split_once('"')
                .map(|(label, _)| label)
        })
}

fn title<'a>(source: &'a str, prefix: &str) -> Option<&'a str> {
    source.lines().find_map(|line| line.strip_prefix(prefix))
}

/// Prefer the default label in a conditional expression; omit key hints.
fn menu_label(expression: &str) -> Option<&str> {
    expression
        .split('"')
        .skip(1)
        .step_by(2)
        .filter_map(|text| {
            let text = text.split("  (").next()?.trim().trim_end_matches(':');
            (!text.is_empty() && !text.starts_with('(')).then_some(text)
        })
        .last()
}
