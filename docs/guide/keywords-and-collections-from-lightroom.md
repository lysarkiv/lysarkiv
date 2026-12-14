### Keywords and collections from Lightroom

The dry run's **COLLECTIONS AND KEYWORDS** section says what the import
brings to the [keyword tree](keywords.md#keywords) and to
[COLLECTIONS](collections.md#collections), and **Show Details (N)** lists what needs a
closer look: keywords whose names had to change, smart collections, and
collection memberships of Lightroom images that are not imported.

- **Keywords** come with their place in Lightroom's tree:
  `Places › Denmark › Copenhagen` lands as Copenhagen under Denmark under
  Places, created where it is missing and reused where it is already here
  (names match ignoring case). Synonyms and the export choices
  (**Include on export**, **Export parents**, **Export synonyms**) come
  too. Only the keywords Lightroom has on at least one photo are imported,
  with the keywords above them; tick **Also import unused keywords (N)**,
  below the policy, to bring the rest of Lightroom's tree as well.
- Each photo gets its Lightroom keywords following **When a photo has
  values**, like the other fields. A photo whose keywords here are the
  same names as Lightroom's, only flat (for example `Places`, `USA` and
  `New York` side by side, as some files store them), is tidied to the
  single path `Places › USA › New York` whatever the policy, and flat
  keywords left on no photo are removed.
- A keyword name containing `,` `;` `>` `›` or `|` (which this app reads as
  separators) has them replaced with `-`; the details list each one.
- **Collections and collection sets** keep their nesting and go at the
  top level of COLLECTIONS, empty ones included. One of the same name and
  kind at the same place is reused, so importing again adds to it rather
  than making a copy; if a set has the name of a collection there (or the
  other way round), it is named “… (Lightroom)”. Photos join their
  collections whatever the policy. Lightroom's Quick Collection becomes a
  collection named **Quick Collection (Lightroom)**; this app's own Quick
  Collection is not changed.
- **Smart collections** are imported, with their rules, when every rule
  has a counterpart here (rating, flag, label, keywords, dates, camera and
  lens, file name, title, caption, folders, collections, format, ISO,
  focal length, aperture, shutter speed and the like). One with a rule
  that does not (for example Lightroom's *Has GPS data*, *Video* or *Edit
  date*) is skipped, and the details list it with that rule. Importing
  again keeps a smart collection already imported as it is, rules and all.
- Importing the same catalog again finds the keywords and collections it
  made last time, even if you renamed or moved them here.

Undo takes the keywords and collections back with the rest of the import.
Any you have used since (given to a photo or added to) are kept, and the
undo step's name says how many.

Each photo also keeps a link to its Lightroom image, which the **Info**
panel (**I**) shows in a **Lightroom** section: the catalog, the path
Lightroom recorded, and the photo's **Reference** (see below). Virtual
copies join their collections as separate versions of the same photo.
