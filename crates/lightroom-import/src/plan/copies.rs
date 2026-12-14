use catalog_sqlite::LightroomCopy;
use serde_json::{Value, json};

use super::{Field, Values, path_key};
use crate::catalog::Image;

pub(super) fn source(image: &Image) -> LightroomCopy {
    LightroomCopy {
        image_id: image.id,
        image_uuid: image.uuid.clone(),
        name: image.copy_name.clone(),
        ..LightroomCopy::default()
    }
}

/// What was shared with the master rather than imported per version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CopyReport {
    pub master_path: String,
    pub image_id: i64,
    pub name: String,
    pub differences: Vec<String>,
}

impl CopyReport {
    pub(super) fn new(
        master_path: String,
        master_image: &Image,
        image: &Image,
        master: &Values,
        copy: &Values,
        version_name: Option<&str>,
    ) -> Self {
        let name = image
            .copy_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("Copy 1");
        let mut differences = Vec::new();
        if let Some(kept) = version_name
            && !catalog_sqlite::lightroom_copy_name_matches(image.copy_name.as_deref(), kept)
        {
            differences.push(format!("Name in Lightroom: {name}; kept here: {kept}"));
        }
        let unset = |field| match field {
            Field::Flag => "unflagged",
            Field::Rating => "no stars",
            _ => "no label",
        };
        for field in [Field::Flag, Field::Rating, Field::Label] {
            let shown = |values: &Values, image: &Image| {
                let value = if field == Field::Label {
                    image.label.clone()
                } else {
                    values.text(field)
                };
                if value.is_empty() {
                    unset(field).to_owned()
                } else if field == Field::Rating {
                    format!("{value}\u{2605}")
                } else {
                    value
                }
            };
            let theirs = shown(copy, image);
            let kept = shown(master, master_image);
            if theirs != kept {
                differences.push(format!("{}: {theirs}; master: {kept}", field.label()));
            }
        }
        if copy.text(Field::Keywords) != master.text(Field::Keywords) {
            let added: Vec<_> = copy
                .keywords
                .iter()
                .filter(|(_, path)| {
                    !master
                        .keywords
                        .iter()
                        .any(|(_, existing)| path_key(existing) == path_key(path))
                })
                .map(|(_, path)| path.join(" \u{203a} "))
                .collect();
            if added.is_empty() {
                differences.push("Keywords: the copy has fewer than the master".to_owned());
            } else {
                differences.push(format!("Copy-only keywords: {}", added.join(", ")));
            }
        }
        Self {
            master_path,
            image_id: image.id,
            name: name.to_owned(),
            differences,
        }
    }

    pub fn detail(&self) -> String {
        let file = self
            .master_path
            .rsplit('/')
            .next()
            .unwrap_or(&self.master_path);
        format!("{file} - {}: {}", self.name, self.differences.join("; "))
    }

    pub(super) fn summary_json(&self) -> Value {
        json!({
            "master": self.master_path,
            "image_id": self.image_id,
            "name": self.name,
            "differences": self.differences,
        })
    }
}

pub(super) fn merge_keywords(master: &mut Values, copy: Values) {
    for (index, path) in copy.keywords {
        let key = path_key(&path);
        if !master
            .keywords
            .iter()
            .any(|(_, existing)| path_key(existing) == key)
        {
            master.keywords.push((index, path));
        }
    }
}
