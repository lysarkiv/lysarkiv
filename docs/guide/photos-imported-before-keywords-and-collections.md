### Photos imported before keywords and collections

Photos imported from Lightroom before this version got their keywords as
the last level only (`Copenhagen`), and no collections. **Library ▸ Apply
Lightroom Collections and Keywords…** fixes them from what the import
kept with each photo, without importing again:

- It shows a dry run first: how many linked photos there are, how many
  will change, and what will be created. Nothing is written until you
  click **Apply**.
- Each photo's keyword moves to its place in the tree, flat copies of its
  levels are tidied away as above, and the photo joins the Lightroom
  collections it was in. A keyword you have taken off a photo since is not
  added back.
- If the `.lrcat` is still where it was imported from, it is read (read
  only) to tell a name containing `/` or `|` from nesting and to bring
  synonyms and export choices. If it is not, the stored paths are split
  at those characters; the details list the collection paths that were
  split, so you can check them.
- Empty collections, empty sets and smart collections were not kept with
  the photos, so they are not created; importing the Lightroom catalog again brings
  them.
- **Cmd-Z** in the Library takes it back as one step. Running it again
  says there is nothing to apply.
