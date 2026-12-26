### Camera profiles

The **Profile** section chooses a DNG camera profile (`.dcp`) for the
photo, such as third-party packs bought for Lightroom or Camera Raw.
Lysarkiv keeps its own **Profiles** folder (by camera), so they
work without Lightroom or Camera Raw: **Settings › Profiles** lists it,
with **Import Profile…**, **Import Folder…**, **Show
Profiles Folder** and **Remove…** for each, and **File › Import from
Lightroom / Camera Raw…** brings over everything at once. Adobe's own
profiles (Adobe Standard, Camera PROVIA/STANDARD, …) are not copied; to
use them in place, turn on **Also read Adobe's profile folders in place** in
Settings › Profiles. The menu lists **None** and the profiles made for the photo's
camera; the list fills in a moment after launch, once the folders have
been read. **None** (the default) is Lysarkiv's own colour.

A DNG that embeds its own profile and renders with it (Apple ProRAW, from
process 14) lists **Embedded (<name>)** before **None**: the profile the
file carries, which is its default. **None** is then a remembered choice
of Lysarkiv's own colour instead. It drops only the embedded profile: Apple's local
tone map (the file's gain map) still applies, so it is not the photo's
look under an older process. Choosing **Embedded** explicitly renders the
same as the default but is remembered, so Copy/paste, Sync and presets
carry it to other photos.

A profile changes the photo's starting colour: its colour matrices and
hue/saturation map act before Exposure, its look table after the tone
and colour sliders, and its tone curve, if it has one, replaces Lysarkiv's
base curve. Every slider keeps working on top.

The photo remembers the profile's name and file. If neither is installed
on this Mac for the photo's camera, the photo shows with Lysarkiv's own colour
and the section says why:

- **Lightroom used Adobe Color; shown with Lysarkiv colour.** One of Adobe's
  own profiles or Looks, from a Lightroom catalog or preset.
- **X is not made for this camera; shown with Lysarkiv colour.** A profile you
  have, but only for other cameras.
- **Profile not installed: X.** Marked **Missing**; import it in Settings
  › Profiles and the photo uses it.

Lysarkiv checks the profile folders every few
seconds, so installing, removing or updating a profile (a Lightroom
update) takes effect without restarting, in Develop, in a comparison, in
the grid's thumbnails, Survey and the offline previews. Right after a
photo opens it may show for a moment without its profile while the file
is read, and a thumbnail keeps its previous look until then. Copy/paste, Sync and presets carry the
profile by name (**Profile** in their checklists), so it applies to other
cameras that have a profile of the same name. A Lightroom preset's or
catalog's **CameraProfile** maps here too, and an Adobe **Look** (such
as Adobe Color) is kept by name; other creative profiles and Lightroom's
`.xmp` camera profiles are not supported yet.

From the command line, `pwl render --profile "Adobe Standard"` (or a
`.dcp` path; `pwl export` takes the same) chooses one. `--profile
embedded` chooses a DNG's embedded profile and `--profile none` (or
`off`) chooses **None**, Lysarkiv's own colour even for a DNG that embeds a
profile. `--camera-profiles DIRS` reads profiles from other folders.
Both warn for a photo whose camera has no such profile.
