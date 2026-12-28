//! Smart collections (#228 step 5): the rules' SQL translation, counts,
//! and how smart collections sit among sets.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    CatalogError, CollectionId, CollectionKind, CollectionRule, CollectionRules, ColorLabel,
    FileIdentity, Flag, KeywordEdit, KeywordTarget, Library, PhotoFilter, PhotoId, RuleEntry,
    RuleField, RuleMatch, RuleOp, SourceFile, VersionId,
};
use photo_metadata::{DescriptiveEdits, EditField};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-smart-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("photos/2024/rome")).expect("workspace");
        fs::create_dir_all(path.join("photos/2025")).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Photos `a` to `f`: a and b in 2024/rome, c in 2024, d to f in 2025.
fn catalog(workspace: &Workspace) -> (Library, Vec<PhotoId>) {
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library
        .open_root(&workspace.0.join("photos"))
        .expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let places = [
        "2024/rome/a.raf",
        "2024/rome/b.raf",
        "2024/c.raf",
        "2025/d.raf",
        "2025/e.pef",
        "2025/f.raf",
    ];
    let files: Vec<SourceFile> = places
        .iter()
        .enumerate()
        .map(|(index, place)| {
            let path = workspace.0.join("photos").join(place);
            fs::write(&path, b"raw").expect("source");
            SourceFile {
                path,
                identity: FileIdentity {
                    byte_size: 3,
                    modified_ns: index as i64,
                    change_token: format!("c{index}"),
                },
            }
        })
        .collect();
    let mut ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    ids.sort_by_key(|id| name_of(&library, id));
    (library, ids)
}

fn name_of(library: &Library, id: &PhotoId) -> String {
    library.photo(id).unwrap().unwrap().file_name
}

/// Writes metadata straight into the catalog, as the indexer would.
fn metadata(workspace: &Workspace, id: &PhotoId, capture: Option<&str>, camera: (&str, &str)) {
    let connection = Connection::open(workspace.catalog()).unwrap();
    connection
        .execute(
            "INSERT OR REPLACE INTO photo_metadata (photo_id, extractor_version, capture_time,
                 make, model, lens, iso, f_number, exposure_time_num, exposure_time_den,
                 focal_length_mm, descriptive_json)
             VALUES (?1, 1, ?2, ?3, ?4, 'XF35mmF1.4 R', 400, 2.8, 1, 250, 35.0,
                 '{\"schema\":3,\"descriptive\":{\"title\":\"Sunset over Ærø\"}}')",
            params![id.as_str(), capture, camera.0, camera.1],
        )
        .unwrap();
}

fn rules(value: Value) -> CollectionRules {
    CollectionRules::from_value(&value).unwrap()
}

fn matched(library: &Library, rules: &CollectionRules) -> Vec<String> {
    let mut names: Vec<String> = library
        .rules_photos(rules, &PhotoFilter::default())
        .unwrap()
        .into_iter()
        .map(|photo| photo.file_name)
        .collect();
    names.sort();
    let count = library.count_rules(rules).unwrap();
    assert_eq!(count, names.len() as u64, "count and photos agree");
    names
}

fn one(field: &str, op: &str, value: Value) -> CollectionRules {
    rules(json!({"rules": [{"field": field, "op": op, "value": value}]}))
}

#[test]
fn culling_rules_match_all_or_any_and_nest_one_level() {
    let workspace = Workspace::new("culling");
    let (mut library, ids) = catalog(&workspace);
    library.set_rating(&ids[..3], 5).unwrap();
    library.set_rating(&ids[3..4], 3).unwrap();
    library.set_flag(&ids[1..2], Flag::Picked).unwrap();
    library.set_flag(&ids[5..], Flag::Rejected).unwrap();
    library
        .set_color_label(&ids[2..4], ColorLabel::Red)
        .unwrap();

    assert_eq!(
        matched(&library, &one("rating", "gte", json!(5))),
        ["a.raf", "b.raf", "c.raf"]
    );
    assert_eq!(
        matched(&library, &one("rating", "eq", json!(0))),
        ["e.pef", "f.raf"]
    );
    assert_eq!(
        matched(&library, &one("flag", "is", json!("picked"))),
        ["b.raf"]
    );
    assert_eq!(
        matched(&library, &one("flag", "is_not", json!("rejected"))),
        ["a.raf", "b.raf", "c.raf", "d.raf", "e.pef"]
    );
    assert_eq!(
        matched(&library, &one("label", "any_of", json!(["red", "blue"]))),
        ["c.raf", "d.raf"]
    );
    assert_eq!(
        matched(&library, &one("reviewed", "is", json!(false))),
        ["e.pef"]
    );
    // Five stars and (red or picked).
    let nested = rules(json!({"match": "all", "rules": [
        {"field": "rating", "op": "gte", "value": 5},
        {"match": "any", "rules": [
            {"field": "label", "op": "is", "value": "red"},
            {"field": "flag", "op": "is", "value": "picked"}]}]}));
    assert_eq!(matched(&library, &nested), ["b.raf", "c.raf"]);
    let any = rules(json!({"match": "any", "rules": [
        {"field": "format", "op": "is", "value": "PEF"},
        {"field": "flag", "op": "is", "value": "picked"}]}));
    assert_eq!(matched(&library, &any), ["b.raf", "e.pef"]);
    assert_eq!(
        matched(&library, &one("format", "is", json!("raw"))).len(),
        6
    );
    // No rules: every photo.
    assert_eq!(matched(&library, &CollectionRules::default()).len(), 6);
}

#[test]
fn keyword_rules_take_subtrees_names_and_synonyms() {
    let workspace = Workspace::new("keywords");
    let (mut library, ids) = catalog(&workspace);
    let levels = |path: &[&str]| {
        path.iter()
            .map(|level| (*level).to_owned())
            .collect::<Vec<_>>()
    };
    let (denmark, _) = library
        .create_keyword(None, &levels(&["Places", "Denmark"]))
        .unwrap();
    let (copenhagen, _) = library
        .create_keyword(Some(denmark), &levels(&["Copenhagen"]))
        .unwrap();
    let (clara, _) = library
        .create_keyword(None, &levels(&["People", "Clara"]))
        .unwrap();
    library
        .edit_keyword(
            clara,
            &KeywordEdit {
                synonyms: Some(vec!["Klara".to_owned()]),
                ..KeywordEdit::default()
            },
        )
        .unwrap();
    let (lily, _) = library
        .create_keyword(None, &levels(&["People", "Lily"]))
        .unwrap();
    library
        .assign_keywords(&ids[0..1], &[KeywordTarget::Existing(copenhagen)], &[])
        .unwrap();
    library
        .assign_keywords(&ids[1..2], &[KeywordTarget::Existing(denmark)], &[])
        .unwrap();
    library
        .assign_keywords(
            &ids[2..3],
            &[
                KeywordTarget::Existing(clara),
                KeywordTarget::Existing(lily),
            ],
            &[],
        )
        .unwrap();
    library
        .assign_keywords(&ids[3..4], &[KeywordTarget::Existing(lily)], &[])
        .unwrap();

    let has = one("keyword", "has", json!(denmark.value()));
    assert_eq!(matched(&library, &has), ["a.raf", "b.raf"]);
    assert_eq!(
        matched(&library, &one("keyword", "has_not", json!(denmark.value()))),
        ["c.raf", "d.raf", "e.pef", "f.raf"]
    );
    assert_eq!(
        matched(&library, &one("keyword", "none", Value::Null)),
        ["e.pef", "f.raf"]
    );
    assert_eq!(
        matched(&library, &one("keyword", "any", Value::Null)).len(),
        4
    );
    // Lightroom's "contains clara lily": either word, in a name, an
    // ancestor's name or a synonym.
    assert_eq!(
        matched(&library, &one("keyword", "contains", json!("clara lily"))),
        ["c.raf", "d.raf"]
    );
    assert_eq!(
        matched(
            &library,
            &one("keyword", "contains_all", json!("CLARA lily"))
        ),
        ["c.raf"]
    );
    assert_eq!(
        matched(&library, &one("keyword", "contains", json!("klara"))),
        ["c.raf"]
    );
    assert_eq!(
        matched(&library, &one("keyword", "contains", json!("places"))),
        ["a.raf", "b.raf"]
    );
    assert_eq!(
        matched(&library, &one("keyword", "not_contains", json!("people"))),
        ["a.raf", "b.raf", "e.pef", "f.raf"]
    );

    // A typed path is stored as the keyword's id, so a rename keeps it.
    let made = library
        .create_smart_collection(
            "Denmark",
            None,
            &one("keyword", "has", json!("Places > Denmark")),
        )
        .unwrap();
    assert_eq!(made.kind, CollectionKind::Smart);
    assert_eq!(made.photos, 2);
    let stored = library.smart_rules(made.id).unwrap();
    assert_eq!(stored.rules().next().unwrap().value, json!(denmark.value()));
    let error = library
        .create_smart_collection("Nowhere", None, &one("keyword", "has", json!("Nowhere")))
        .unwrap_err();
    assert!(
        error.to_string().contains("there is no keyword Nowhere"),
        "{error}"
    );
}

#[test]
fn dates_metadata_and_text_rules() {
    let workspace = Workspace::new("dates");
    let (library, ids) = catalog(&workspace);
    let today: String = Connection::open(workspace.catalog())
        .unwrap()
        .query_row("SELECT date('now', 'localtime')", [], |row| row.get(0))
        .unwrap();
    metadata(
        &workspace,
        &ids[0],
        Some("2013-06-01T10:00:00"),
        ("FUJIFILM", "X-T5"),
    );
    metadata(
        &workspace,
        &ids[1],
        Some("2014-01-01T00:00:00"),
        ("PENTAX", "K-1"),
    );
    metadata(
        &workspace,
        &ids[2],
        Some(&format!("{today}T08:00:00")),
        ("FUJIFILM", "GFX 50R"),
    );
    metadata(&workspace, &ids[3], None, ("FUJIFILM", "X100V"));

    let between = rules(json!({"rules": [{"field": "capture_date", "op": "between",
        "value": "2013-01-01", "value2": "2013-12-31"}]}));
    assert_eq!(matched(&library, &between), ["a.raf"]);
    assert_eq!(
        matched(
            &library,
            &one("capture_date", "before", json!("2014-01-01"))
        ),
        ["a.raf"]
    );
    let last = rules(json!({"rules": [{"field": "capture_date", "op": "in_last",
        "value": 12, "unit": "months"}]}));
    assert_eq!(matched(&library, &last), ["c.raf"]);
    let not_last = rules(
        json!({"rules": [{"field": "capture_date", "op": "not_in_last",
        "value": 2, "unit": "weeks"}]}),
    );
    // Photos without a date match no date rule.
    assert_eq!(matched(&library, &not_last), ["a.raf", "b.raf"]);

    assert_eq!(
        matched(&library, &one("camera", "contains", json!("x100v k-1"))),
        ["b.raf", "d.raf"]
    );
    assert_eq!(
        matched(
            &library,
            &one("camera", "contains_all", json!("fujifilm x-"))
        ),
        ["a.raf"]
    );
    assert_eq!(
        matched(&library, &one("camera", "is", json!("pentax k-1"))),
        ["b.raf"]
    );
    assert_eq!(
        matched(&library, &one("lens", "starts_with", json!("xf35"))).len(),
        4
    );
    assert_eq!(
        matched(&library, &one("file_name", "ends_with", json!(".PEF"))),
        ["e.pef"]
    );
    assert_eq!(matched(&library, &one("iso", "gte", json!(400))).len(), 4);
    assert_eq!(
        matched(&library, &one("aperture", "eq", json!(2.8))).len(),
        4
    );
    assert_eq!(
        matched(&library, &one("shutter", "lte", json!(0.004))).len(),
        4
    );
    let focal = rules(json!({"rules": [{"field": "focal_length", "op": "between",
        "value": 50, "value2": 20}]}));
    assert_eq!(matched(&library, &focal).len(), 4);

    // The title: the file's, unless the catalog's edit replaces or clears it.
    let title = one("title", "contains", json!("ærø"));
    assert_eq!(matched(&library, &title).len(), 4);
    let connection = Connection::open(workspace.catalog()).unwrap();
    connection
        .execute(
            "INSERT INTO photo_descriptive_edits (photo_id, edits_json, updated_unix_ms)
             VALUES (?1, '{\"schema\":1,\"edits\":{\"title\":\"\"}}', 0),
                    (?2, '{\"schema\":1,\"edits\":{\"title\":\"ÆRØ by night\"}}', 0)",
            params![ids[0].as_str(), ids[4].as_str()],
        )
        .unwrap();
    assert_eq!(
        matched(&library, &title),
        ["b.raf", "c.raf", "d.raf", "e.pef"]
    );
    assert_eq!(
        matched(&library, &one("title", "empty", Value::Null)),
        ["a.raf", "f.raf"]
    );
}

/// Descriptive metadata and GPS straight into the catalog, as the indexer
/// would write them.
fn described(workspace: &Workspace, id: &PhotoId, descriptive: Value, details: Option<Value>) {
    Connection::open(workspace.catalog())
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO photo_metadata (photo_id, extractor_version,
                 descriptive_json, details_json)
             VALUES (?1, 1, ?2, ?3)",
            params![
                id.as_str(),
                json!({"schema": 1, "descriptive": descriptive}).to_string(),
                details.map(|details| json!({"schema": 1, "details": details}).to_string()),
            ],
        )
        .unwrap();
}

/// Photos a to f with creators, copyright and location (#191 D): a with
/// everything, b with GPS only, c with its city edited away and its
/// creator edited, d with only an edited country, e with a headline and a
/// country code, f with nothing.
fn described_catalog(workspace: &Workspace) -> (Library, Vec<PhotoId>) {
    let (mut library, ids) = catalog(workspace);
    described(
        workspace,
        &ids[0],
        json!({"creators": ["Jane Doe", "Bob Ray"], "copyright": "© Jane Doe",
            "location": {"city": "Copenhagen", "country": "Denmark"}}),
        None,
    );
    described(
        workspace,
        &ids[1],
        json!({"creators": ["Bob Ray"]}),
        Some(json!({"capture": {"gps": {"latitude": 55.68, "longitude": 12.57}}})),
    );
    described(
        workspace,
        &ids[2],
        json!({"creators": ["Bob Ray"], "location": {"city": "Aarhus"}}),
        None,
    );
    described(
        workspace,
        &ids[4],
        json!({"headline": "Harbour at night", "location": {"country_code": "DK"}}),
        None,
    );
    let mut c = DescriptiveEdits::default();
    c.set_text(EditField::City, "");
    c.set_text(EditField::Creator, "Ann Lee");
    let mut d = DescriptiveEdits::default();
    d.set_text(EditField::Country, "Sweden");
    library
        .set_descriptive_edits(&[(ids[2].clone(), c), (ids[3].clone(), d)])
        .unwrap();
    (library, ids)
}

#[test]
fn creator_copyright_and_location_rules() {
    let workspace = Workspace::new("described");
    let (library, _) = described_catalog(&workspace);
    let check = |field: &str, op: &str, value: Value, expected: &[&str]| {
        assert_eq!(
            matched(&library, &one(field, op, value.clone())),
            expected,
            "{field} {op} {value}"
        );
    };
    // One of several creators; the catalog's edit replaces the file's.
    check("creator", "is", json!("JANE DOE"), &["a.raf"]);
    check("creator", "is", json!("bob ray"), &["a.raf", "b.raf"]);
    check(
        "creator",
        "is_not",
        json!("bob ray"),
        &["c.raf", "d.raf", "e.pef", "f.raf"],
    );
    check("creator", "starts_with", json!("ann"), &["c.raf"]);
    check("creator", "ends_with", json!("ray"), &["a.raf", "b.raf"]);
    check("creator", "contains_all", json!("jane bob"), &["a.raf"]);
    check(
        "creator",
        "empty",
        Value::Null,
        &["d.raf", "e.pef", "f.raf"],
    );
    check("copyright", "contains", json!("jane"), &["a.raf"]);
    check(
        "copyright",
        "empty",
        Value::Null,
        &["b.raf", "c.raf", "d.raf", "e.pef", "f.raf"],
    );
    check("city", "is", json!("copenhagen"), &["a.raf"]);
    check("city", "contains", json!("aarhus"), &[]);
    check("country", "is", json!("sweden"), &["d.raf"]);
    check("country", "not_empty", Value::Null, &["a.raf", "d.raf"]);
    // GPS or any location text, edits included.
    check(
        "has_location",
        "is",
        json!(true),
        &["a.raf", "b.raf", "d.raf", "e.pef"],
    );
    check("has_location", "is", json!(false), &["c.raf", "f.raf"]);
}

#[test]
fn search_finds_creators_copyright_headline_and_places() {
    let workspace = Workspace::new("search-described");
    let (library, _) = described_catalog(&workspace);
    let every = CollectionRules::default();
    let all = library
        .rules_photos(&every, &PhotoFilter::default())
        .unwrap();
    let search = |text: &str| -> Vec<String> {
        let filter = PhotoFilter {
            text: text.into(),
            ..PhotoFilter::default()
        };
        let mut names: Vec<String> = library
            .rules_photos(&every, &filter)
            .unwrap()
            .into_iter()
            .map(|photo| photo.file_name)
            .collect();
        names.sort();
        let mut matched: Vec<String> = all
            .iter()
            .filter(|photo| filter.matches(photo))
            .map(|photo| photo.file_name.clone())
            .collect();
        matched.sort();
        assert_eq!(names, matched, "{text}: the catalog and matches agree");
        names
    };
    assert_eq!(search("copenhagen"), ["a.raf"]);
    assert_eq!(search("Bob"), ["a.raf", "b.raf"]);
    assert_eq!(search("ann lee"), ["c.raf"], "the edited creator");
    assert_eq!(search("aarhus"), Vec::<String>::new(), "edited away");
    assert_eq!(search("sweden"), ["d.raf"]);
    assert_eq!(search("harbour"), ["e.pef"]);
    assert_eq!(search("dk"), ["e.pef"]);
    assert_eq!(search("© jane"), ["a.raf"]);
}

#[test]
fn location_rules_are_per_photo_beside_version_rules() {
    let workspace = Workspace::new("described-versions");
    let (mut library, ids) = described_catalog(&workspace);
    for photo in [&ids[0], &ids[2]] {
        library
            .create_version(&VersionId::original_of(photo), Some("B&W"))
            .unwrap();
    }
    let located = library
        .create_smart_collection("Located", None, &one("has_location", "is", json!(true)))
        .unwrap();
    assert_eq!(located.photos, 4);
    // A photo-level rule shows every version of a matching photo.
    let shown = library.collection_versions(located.id).unwrap();
    assert_eq!(shown[&ids[0]].len(), 2);

    let located_bw = rules(json!({"rules": [
        {"field": "has_location", "op": "is", "value": true},
        {"field": "version_name", "op": "is", "value": "b&w"}]}));
    assert_eq!(matched(&library, &located_bw), ["a.raf"]);
    let both = library
        .create_smart_collection("Located B&W", None, &located_bw)
        .unwrap();
    let shown = library.collection_versions(both.id).unwrap();
    assert_eq!(shown.keys().collect::<Vec<_>>(), [&ids[0]]);
    assert_eq!(shown[&ids[0]].len(), 1);
    assert_eq!(shown[&ids[0]][0].name, "B&W");

    assert_eq!(
        matched(
            &library,
            &one("collection", "in", json!(located.id.value()))
        ),
        ["a.raf", "b.raf", "d.raf", "e.pef"]
    );
    assert_eq!(
        matched(
            &library,
            &one("collection", "not_in", json!(located.id.value()))
        ),
        ["c.raf", "f.raf"]
    );
    assert_eq!(
        matched(
            &library,
            &one("collection", "not_in", json!(both.id.value()))
        ),
        ["b.raf", "c.raf", "d.raf", "e.pef", "f.raf"]
    );
}

#[test]
fn place_and_link_rules() {
    let workspace = Workspace::new("places");
    let (library, ids) = catalog(&workspace);
    let photo = library.photo(&ids[0]).unwrap().unwrap();
    let volume = photo.volume.value();
    let (_, relative) = library
        .folder_at(&workspace.0.join("photos/2024"))
        .unwrap()
        .expect("catalogued folder");
    let folder = one("folder", "in", json!({"volume": volume, "path": relative}));
    assert_eq!(matched(&library, &folder), ["a.raf", "b.raf", "c.raf"]);
    let outside = one(
        "folder",
        "not_in",
        json!({"volume": volume, "path": relative}),
    );
    assert_eq!(matched(&library, &outside), ["d.raf", "e.pef", "f.raf"]);
    assert_eq!(
        matched(&library, &one("volume", "on", json!(volume))).len(),
        6
    );
    assert_eq!(
        matched(&library, &one("availability", "is", json!("online"))).len(),
        6
    );
    assert!(matched(&library, &one("lightroom", "any", Value::Null)).is_empty());
    assert_eq!(
        matched(&library, &one("develop", "is", json!(false))).len(),
        6
    );
    let error = library
        .check_rules(&one("volume", "on", json!(9999)), None)
        .unwrap_err();
    assert!(error.to_string().contains("no volume 9999"), "{error}");
}

#[test]
fn folder_choices_include_empty_roots_and_intermediate_folders_after_remount() {
    let workspace = Workspace::new("folder-choices");
    let (mut library, _) = catalog(&workspace);
    let root = library.open_root(&workspace.0.join("photos")).unwrap();
    let scan = library.begin_scan(root.id).unwrap();
    let files: Vec<_> = ["trips/rome/g.raf", "trips-old/h.raf"]
        .into_iter()
        .map(|name| SourceFile {
            path: workspace.0.join("photos").join(name),
            identity: FileIdentity {
                byte_size: 3,
                modified_ns: 0,
                change_token: name.into(),
            },
        })
        .collect();
    library.register(scan, &files).unwrap();
    let (_, relative) = library
        .locate(&workspace.0.join("photos/trips"))
        .unwrap()
        .unwrap();
    let folders = one(
        "folder",
        "in",
        json!({ "volume": root.volume.value(), "path": relative }),
    );
    library
        .check_rules(&folders, None)
        .expect("intermediate folder");
    assert_eq!(matched(&library, &folders), ["g.raf"]);
    assert_eq!(
        matched(
            &library,
            &one(
                "folder",
                "not_in",
                json!({ "volume": root.volume.value(), "path": relative })
            )
        )
        .len(),
        7,
        "a common prefix is not a child"
    );
    let empty = library.open_root(&workspace.0.join("empty")).unwrap();
    let (_, empty_path) = library.locate(&empty.path).unwrap().unwrap();
    let empty_rule = one(
        "folder",
        "in",
        json!({ "volume": empty.volume.value(), "path": empty_path }),
    );
    library
        .check_rules(&empty_rule, None)
        .expect("empty catalogued root");
    assert!(matched(&library, &empty_rule).is_empty());
    library
        .set_volume_state(root.volume, catalog_sqlite::VolumeState::Offline)
        .unwrap();
    library
        .set_volume_mount(root.volume, &workspace.0.join("new-mount"))
        .unwrap();
    library
        .check_rules(&folders, None)
        .expect("same place after remount");
    assert_eq!(matched(&library, &folders), ["g.raf"]);
    library
        .check_rules(&empty_rule, None)
        .expect("empty root after remount");
    let unknown = one(
        "folder",
        "in",
        json!({ "volume": root.volume.value(), "path": "not/catalogued" }),
    );
    assert!(library.check_rules(&unknown, None).is_err());
}

#[test]
fn folder_rules_reject_ancestors_of_a_catalogued_root() {
    let workspace = Workspace::new("folder-ancestors");
    let (mut library, _) = catalog(&workspace);
    let pictures = workspace.0.join("Users/someone/Pictures");
    let root = library.open_root(&pictures).unwrap();
    let scan = library.begin_scan(root.id).unwrap();
    let file = SourceFile {
        path: pictures.join("trips/2024/a.raf"),
        identity: FileIdentity {
            byte_size: 3,
            modified_ns: 0,
            change_token: "a".into(),
        },
    };
    library.register(scan, &[file]).unwrap();
    let rule = |path: &str| {
        one(
            "folder",
            "in",
            json!({ "volume": root.volume.value(), "path": path }),
        )
    };
    let relative = |path: &std::path::Path| library.locate(path).unwrap().unwrap().1;

    let trips = relative(&pictures.join("trips"));
    library
        .check_rules(&rule(&trips), None)
        .expect("intermediate folder");
    assert_eq!(matched(&library, &rule(&trips)), ["a.raf"]);

    // `Users` as a stored volume path, and `/Users` as a legacy raw path
    // resolved through `locate`, are both above the only catalogued root.
    let users = relative(&workspace.0.join("Users"));
    assert!(users.ends_with("Users"), "{users}");
    let error = library.check_rules(&rule(&users), None).unwrap_err();
    assert!(error.to_string().contains("there is no folder"), "{error}");
    let users_bare = users.rsplit('/').next().unwrap();
    assert!(library.check_rules(&rule(users_bare), None).is_err());
    let home = relative(&workspace.0.join("Users/someone"));
    assert!(library.check_rules(&rule(&home), None).is_err());

    // Legacy raw absolute paths, as `rule_folder` resolves them: every real
    // ancestor of the catalogued root (like `/Users` on a Mac home). A volume
    // root resolves to "", the whole-volume rule main already accepts.
    let mut checked = 0;
    for raw in pictures.ancestors().skip(1) {
        assert!(raw.is_absolute(), "{}", raw.display());
        let (volume, path) = library.locate(raw).unwrap().expect("on a volume");
        if path.is_empty() {
            continue;
        }
        checked += 1;
        let raw_rule = one(
            "folder",
            "in",
            json!({ "volume": volume.value(), "path": path }),
        );
        assert!(
            library.check_rules(&raw_rule, None).is_err(),
            "raw {} accepted as {path:?}",
            raw.display()
        );
    }
    assert!(checked >= 2, "too few raw ancestors checked: {checked}");
}

#[test]
fn smart_collections_in_sets_count_and_refer_to_collections() {
    let workspace = Workspace::new("sets");
    let (mut library, ids) = catalog(&workspace);
    library.set_rating(&ids[..2], 5).unwrap();
    let set = library
        .create_collection(CollectionKind::Set, "Books", None)
        .unwrap();
    let manual = library
        .create_collection(CollectionKind::Collection, "Picks", Some(set.id))
        .unwrap();
    library.add_to_collection(manual.id, &ids[4..5]).unwrap();
    let five = library
        .create_smart_collection("Five Stars", Some(set.id), &one("rating", "gte", json!(5)))
        .unwrap();
    assert_eq!(five.photos, 2);

    let counts = library.smart_counts().unwrap();
    assert_eq!(counts.get(&five.id), Some(&2));
    assert_eq!(
        counts.get(&set.id),
        Some(&3),
        "the set counts its smart members"
    );
    assert_eq!(
        counts.get(&manual.id),
        None,
        "manual counts come from collections()"
    );
    let shown: Vec<String> = library
        .collection_photos(set.id, &PhotoFilter::default())
        .unwrap()
        .into_iter()
        .map(|photo| photo.file_name)
        .collect();
    assert_eq!(shown, ["a.raf", "b.raf", "e.pef"]);
    assert_eq!(library.collection_photo_ids(five.id).unwrap().len(), 2);

    // Ratings change: the smart collection follows, nothing is stored.
    library.set_rating(&ids[..1], 2).unwrap();
    assert_eq!(library.smart_counts().unwrap().get(&five.id), Some(&1));

    // In a collection, in a set (smart ones included), not in one.
    assert_eq!(
        matched(&library, &one("collection", "in", json!(set.id.value()))),
        ["b.raf", "e.pef"]
    );
    assert_eq!(
        matched(
            &library,
            &one("collection", "not_in", json!(five.id.value()))
        )
        .len(),
        5
    );
    // A smart collection cannot lead back to itself.
    let error = library
        .set_smart_rules(five.id, &one("collection", "in", json!(set.id.value())))
        .unwrap_err();
    assert!(matches!(error, CatalogError::InvalidRules(_)), "{error}");

    // Editing returns the old rules for undo.
    let old = library
        .set_smart_rules(five.id, &one("rating", "gte", json!(4)))
        .unwrap();
    assert_eq!(old, one("rating", "gte", json!(5)));
    library.set_smart_rules(five.id, &old).unwrap();

    // Delete and undo keep the rules.
    let deleted = library.delete_collection(set.id).unwrap();
    library.restore_collections(&deleted).unwrap();
    assert_eq!(library.smart_rules(five.id).unwrap(), old);
    assert!(library.add_to_collection(five.id, &ids[..1]).is_err());
    assert!(
        library
            .create_collection(CollectionKind::Smart, "No rules", None)
            .is_err()
    );
}

#[test]
fn a_deleted_item_matches_nothing() {
    let workspace = Workspace::new("deleted");
    let (mut library, ids) = catalog(&workspace);
    let picks = library
        .create_collection(CollectionKind::Collection, "Picks", None)
        .unwrap();
    library.add_to_collection(picks.id, &ids[..2]).unwrap();
    let rules = CollectionRules {
        matching: RuleMatch::All,
        entries: vec![RuleEntry::Rule(CollectionRule::new(
            RuleField::Collection,
            RuleOp::In,
            json!(picks.id.value()),
        ))],
    };
    let smart = library
        .create_smart_collection("From picks", None, &rules)
        .unwrap();
    assert_eq!(smart.photos, 2);
    library.delete_collection(picks.id).unwrap();
    assert_eq!(library.smart_counts().unwrap().get(&smart.id), Some(&0));
    assert_eq!(
        library
            .collection_photos(smart.id, &PhotoFilter::default())
            .unwrap()
            .len(),
        0
    );
    let unknown = CollectionId::from_catalog(9999);
    assert!(library.smart_rules(unknown).is_err());
}

/// Smart collections at the scale of a large catalog: 100,000 photos with
/// ratings, flags, labels, capture dates, cameras and three of 2,000 leaf
/// keywords each, in 100 folders. A measurement, not a check; run it with
/// `cargo test --release -p catalog-sqlite --test smart -- --ignored --nocapture at_scale`.
#[test]
#[ignore = "a measurement: builds a 100,000-photo catalog"]
fn smart_collections_at_scale() {
    use std::time::Instant;

    const PHOTOS: usize = 100_000;
    const LEAVES: usize = 2_000;
    fn ms(started: Instant) -> f64 {
        started.elapsed().as_secs_f64() * 1000.0
    }
    /// The median of `runs` timings of `work`, and its last answer.
    fn median<T>(runs: usize, mut work: impl FnMut() -> T) -> (f64, T) {
        let mut times = Vec::new();
        let mut last = None;
        for _ in 0..runs {
            let started = Instant::now();
            last = Some(work());
            times.push(ms(started));
        }
        times.sort_by(f64::total_cmp);
        (times[times.len() / 2], last.expect("a run"))
    }

    let workspace = Workspace::new("scale");
    let started = Instant::now();
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let photos = workspace.0.join("photos");
    let root = library.open_root(&photos).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..PHOTOS)
        .map(|index| SourceFile {
            path: photos.join(format!(
                "{}/{:02}/{index:06}.{}",
                2015 + index % 10,
                index / 1000 % 10,
                // format-list: ok (two formats of synthetic photos)
                if index % 10 == 0 { "pef" } else { "raf" }
            )),
            identity: FileIdentity {
                byte_size: 3,
                modified_ns: index as i64,
                change_token: format!("c{index}"),
            },
        })
        .collect();
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .finish_scan(scan, catalog_sqlite::ScanOutcome::Completed)
        .expect("finish");
    {
        let mut connection = Connection::open(workspace.catalog()).unwrap();
        let transaction = connection.transaction().unwrap();
        {
            let mut insert = transaction
                .prepare(
                    "INSERT OR REPLACE INTO photo_metadata (photo_id, extractor_version,
                         capture_time, make, model, lens, iso, f_number, exposure_time_num,
                         exposure_time_den, focal_length_mm, descriptive_json)
                     VALUES (?1, 1, ?2, 'FUJIFILM', ?3, 'XF35mmF1.4 R', ?4, 2.8, 1, 250,
                         35.0, '{\"schema\":3,\"descriptive\":{\"title\":\"Sunset\"}}')",
                )
                .unwrap();
            for (index, id) in ids.iter().enumerate() {
                let day = index % 3650;
                let capture = format!(
                    "{}-{:02}-{:02}T12:00:00",
                    2016 + day / 365,
                    day % 365 / 31 + 1,
                    day % 28 + 1
                );
                let model = ["X-T5", "X100V", "GFX 50R", "X-Pro2"][index % 4];
                insert
                    .execute(params![id.as_str(), capture, model, 100 << (index % 6)])
                    .unwrap();
            }
        }
        transaction.commit().unwrap();
    }
    for stars in 1..=5u8 {
        let rated: Vec<PhotoId> = ids
            .iter()
            .enumerate()
            .filter(|(index, _)| index % 6 == usize::from(stars))
            .map(|(_, id)| id.clone())
            .collect();
        library.set_rating(&rated, stars).unwrap();
    }
    let picked: Vec<PhotoId> = ids.iter().step_by(7).cloned().collect();
    library.set_flag(&picked, Flag::Picked).unwrap();
    let red: Vec<PhotoId> = ids.iter().step_by(11).cloned().collect();
    library.set_color_label(&red, ColorLabel::Red).unwrap();
    let mut leaves = Vec::new();
    for group in 0..20 {
        let (parent, _) = library
            .create_keyword(None, &[format!("Group {group:02}")])
            .unwrap();
        for leaf in 0..LEAVES / 20 {
            let (id, _) = library
                .create_keyword(Some(parent), &[format!("Leaf {group:02}-{leaf:03}")])
                .unwrap();
            leaves.push(id);
        }
    }
    for (index, chunk) in ids.chunks(50).enumerate() {
        let targets: Vec<KeywordTarget> = [index * 7, index * 13 + 1, index * 31 + 2]
            .iter()
            .map(|n| KeywordTarget::Existing(leaves[n % LEAVES]))
            .collect();
        library.assign_keywords(chunk, &targets, &[]).unwrap();
    }
    let manual = library
        .create_collection(CollectionKind::Collection, "Book", None)
        .unwrap();
    library.add_to_collection(manual.id, &ids[..5_000]).unwrap();
    println!("built the catalog: {:.0} ms", ms(started));
    let volume = library.photo(&ids[0]).unwrap().unwrap().volume.value();
    let (_, month) = library
        .folder_at(&photos.join("2019/03"))
        .unwrap()
        .expect("catalogued folder");

    let cases = [
        (
            "rating >= 4",
            json!({"rules": [{"field": "rating", "op": "gte", "value": 4}]}),
        ),
        (
            "picked and red",
            json!({"rules": [
            {"field": "flag", "op": "is", "value": "picked"},
            {"field": "label", "op": "is", "value": "red"}]}),
        ),
        (
            "keyword Group 03 (100 leaves)",
            json!({"rules": [
            {"field": "keyword", "op": "has", "value": "Group 03"}]}),
        ),
        (
            "capture date in the last 12 months",
            json!({"rules": [
            {"field": "capture_date", "op": "in_last", "value": 12, "unit": "months"}]}),
        ),
        (
            "capture 2019, X100V",
            json!({"rules": [
            {"field": "capture_date", "op": "between", "value": "2019-01-01",
             "value2": "2019-12-31"},
            {"field": "camera", "op": "contains", "value": "x100v"}]}),
        ),
        (
            "captured in 2019",
            json!({"rules": [
            {"field": "capture_date", "op": "between", "value": "2019-01-01",
             "value2": "2019-12-31"}]}),
        ),
        (
            "camera contains x100v",
            json!({"rules": [
            {"field": "camera", "op": "contains", "value": "x100v"}]}),
        ),
        (
            "in folder 2019/03",
            json!({"rules": [
            {"field": "folder", "op": "in", "value": {"volume": volume, "path": month}}]}),
        ),
        (
            "in Book, not rated",
            json!({"rules": [
            {"field": "collection", "op": "in", "value": manual.id.value()},
            {"field": "rating", "op": "eq", "value": 0}]}),
        ),
        (
            "title contains sun, ISO >= 800",
            json!({"rules": [
            {"field": "title", "op": "contains", "value": "sun"},
            {"field": "iso", "op": "gte", "value": 800}]}),
        ),
        (
            "5 stars and (Group 01 or Group 02 or picked)",
            json!({"match": "all", "rules": [
            {"field": "rating", "op": "gte", "value": 5},
            {"match": "any", "rules": [
                {"field": "keyword", "op": "has", "value": "Group 01"},
                {"field": "keyword", "op": "has", "value": "Group 02"},
                {"field": "flag", "op": "is", "value": "picked"}]}]}),
        ),
    ];
    let mut smart = Vec::new();
    for (name, value) in &cases {
        let rules = rules(value.clone());
        let (took, count) = median(5, || library.count_rules(&rules).unwrap());
        let made = library.create_smart_collection(name, None, &rules).unwrap();
        let (grid, shown) = median(3, || {
            library
                .collection_photos(made.id, &PhotoFilter::default())
                .unwrap()
                .len()
        });
        let (members, ids) = median(3, || library.collection_photo_ids(made.id).unwrap().len());
        assert_eq!(count as usize, shown);
        assert_eq!(shown, ids);
        println!(
            "{name}: {count} photos; count {took:.1} ms, grid load {grid:.1} ms, \
             member ids {members:.1} ms"
        );
        smart.push(made.id);
    }
    let (took, counts) = median(5, || library.smart_counts().unwrap());
    println!(
        "every smart collection's count ({} collections): {took:.1} ms",
        counts.len()
    );
    let (took, all) = median(3, || {
        library.all_photos(&PhotoFilter::default()).unwrap().len()
    });
    println!("for comparison, All Photos' grid load ({all} photos): {took:.1} ms");
    if let Some(keep) = lysarkiv_env::var_os("LYSARKIV_SMART_BENCH_KEEP") {
        drop(library);
        fs::copy(workspace.catalog(), keep).unwrap();
    }
}
