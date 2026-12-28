#!/usr/bin/env python3
"""Applies the sample set's culling and edits through Lysarkiv's control
channel and takes the README screenshots. See "Control channel and
screenshots" in docs/development.md.

    readme_shots.py SPEC OUT (--photos DIR | --existing [--culling])
                    [--work DIR] [--binary PATH] [--pack TAR]
                    [--keep-open] [--grid-only | --no-export]

A fresh run (--photos DIR, the folder with the 12 sample RAFs) deletes
WORK, copies the RAFs into WORK/Photos/Sample photos, and applies SPEC's
culling and edits to a new archive, WORK/Archives/Samples.lysarkiv.
--existing launches on the archive and photos already in WORK (for
example an archive edited on another Mac and put back there) and applies
no edits or culling from SPEC; with --culling it also sets every photo's
flag, stars and label to SPEC's. Both runs set up the sample collections
for the grid shot. WORK is kept after quitting. A fresh run deletes
WORK only if it is missing, empty or marked with .readme-shots-work
(written when the script makes it), and refuses PHOTOS or OUT inside
WORK. --pack TAR (fresh runs)
then writes WORK's archive and photos to TAR, to edit them on another Mac.

WORK defaults to /Users/Shared/lysarkiv-readme. An archive stores each
folder's path on its volume, so an archive edited at that same path on
another Mac opens with its photos found, with no Find Missing Folder.

SPEC (samples.json) lists each photo's flag, stars, label and develop
settings (`set`: develop.set ids, `wb`: a white balance mode,
`straighten`: degrees clockwise, set in the crop tool, `film`: a stock and
paper by name plus develop.film.set values). Photos marked
`grid_unedited` are shown unedited in the grid shot and edited after it.

It writes to OUT: grid.jpg (1280x740, Archive sidebar shown), develop.jpg
and film.jpg (1280x800), and, unless --no-export, exports/ (every photo
edited, 1600 px) and contact-sheet.jpg. --grid-only stops after grid.jpg.
The raw PNGs are saved by the app in its control folder.

Run it from the repository root after building the demo app
(target/demo/lysarkiv). Needs Pillow, and LYSARKIV_FILM_PACK set to the
film starter pack ZIP.
"""
import argparse, json, os, shutil, socket, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
WORK = Path("/Users/Shared/lysarkiv-readme")
FOLDER = WORK / "Photos" / "Sample photos"

GRID = {"hero": "DSCF9953.RAF", "size": (1280, 740)}
COLLECTIONS = {
    "Mallorca": ("0289", "0299", "0338", "0347", "0352", "0354"),
    "Beach": ("9887", "9909", "9936", "9953", "9957", "9970"),
}
DEVELOP = {"photo": "DSCF0289.RAF", "size": (1280, 800)}
FILM = {"photo": "DSCF0354.RAF", "size": (1280, 800)}
SETTLE_MS = 120_000


class Client:
    def __init__(self, control_dir):
        info = json.loads((control_dir / "control.json").read_text())
        self.token = info["token"]
        self.sock = socket.create_connection(("127.0.0.1", info["port"]))
        self.file = self.sock.makefile("rw")
        self.next = 1

    def call(self, method, params=None):
        request = {"id": self.next, "token": self.token, "method": method, "params": params or {}}
        self.next += 1
        self.file.write(json.dumps(request) + "\n")
        self.file.flush()
        answer = json.loads(self.file.readline())
        if not answer.get("ok"):
            raise RuntimeError(f"{method} {params}: {answer.get('error')}")
        return answer["result"]

    def run(self, command, params=None):
        # Develop's controls are disabled for a moment while a photo opens.
        for _ in range(100):
            try:
                return self.call("commands.execute", {"id": command, "params": params or {}})
            except RuntimeError as error:
                if "is disabled" not in str(error):
                    raise
                last = error
                time.sleep(0.1)
        raise last

    def grid(self):
        """Back to the grid; view.grid is disabled while the grid shows."""
        try:
            self.call("commands.execute", {"id": "view.grid", "params": {}})
        except RuntimeError as error:
            if "is disabled" not in str(error):
                raise

    def open(self, index):
        self.grid()
        self.run("library.select", {"index": index})
        self.run("library.open")
        self.settle()

    def settle(self):
        return self.call("ui.settle", {"timeout_ms": SETTLE_MS})["inspect"]

    def inspect(self):
        return self.call("ui.inspect")

    def resize(self, width, height):
        self.call("window.resize", {"width": width, "height": height})
        for _ in range(100):
            window = self.inspect()["window"]
            size = window.get("size") or window
            if round(size.get("width", 0)) == width and round(size.get("height", 0)) == height:
                return
            time.sleep(0.05)
        print(f"warning: window is {window}, asked for {width}x{height}", file=sys.stderr)

    def shot(self, name):
        result = self.call("ui.screenshot", {"name": f"{name}.png", "timeout_ms": SETTLE_MS})
        return Path(result["path"])


MARKER = ".readme-shots-work"


def same(a, b):
    try:
        return os.path.samefile(a, b)
    except OSError:
        return False


def inside(path, folder):
    """True if PATH is FOLDER or inside it. Compares folders by identity,
    not by name, since APFS usually ignores case and resolve() keeps the
    case typed. Parts of PATH that don't exist yet can't match, so their
    nearest existing parent decides. A FOLDER that doesn't exist yet is
    compared by name, ignoring case."""
    path, folder = Path(path).resolve(), Path(folder).resolve()
    steps = (path, *path.parents)
    if folder.exists():
        return any(same(step, folder) for step in steps)
    return any(str(step).casefold() == str(folder).casefold() for step in steps)


def check_work(work, photos, out):
    """Returns why WORK, PHOTOS (None with --existing) and OUT can't be
    used, or None. A fresh run deletes WORK, so it must be missing, empty
    or marked as made by this script. Paths are resolved first, so `..`
    and symlinks can't hide one folder inside another."""
    work = Path(work).resolve()
    out = None if out is None else Path(out).resolve()
    photos = None if photos is None else Path(photos).resolve()
    if out is not None and inside(out, work):
        return f"{out} is inside the work folder {work}"
    if photos is None:
        return None
    if inside(photos, work):
        return f"{photos} is inside the work folder {work}"
    if inside(Path.home().resolve(), work) or len(work.parts) < 3:
        return f"refusing to use {work} as the work folder"
    if work.exists():
        if not work.is_dir():
            return f"{work} is not a folder"
        if any(work.iterdir()) and not (work / MARKER).is_file():
            return f"{work} is not empty and has no {MARKER}, so this script didn't make it"
    return None


def launch(binary, spec, out, photos):
    if photos is None:
        if not (WORK / "Archives" / "Samples.lysarkiv").exists():
            raise RuntimeError(f"no archive in {WORK}")
        stale = WORK / "control" / "control.json"
        if stale.exists():
            stale.unlink()
    else:
        problem = check_work(WORK, photos, out)
        if problem:
            raise RuntimeError(problem)
        if WORK.exists():
            shutil.rmtree(WORK)
        FOLDER.mkdir(parents=True)
        (WORK / MARKER).write_text("Made by docs/tools/readme-shots/readme_shots.py, which deletes it on a fresh run.\n")
        for photo in spec["photos"]:
            source, target = photos / photo["file"], FOLDER / photo["file"]
            # An APFS clone where the volume allows it, else a plain copy.
            if subprocess.run(["cp", "-c", source, target], stderr=subprocess.DEVNULL).returncode:
                shutil.copyfile(source, target)
    control = WORK / "control"
    for sub in ("control", "data", "presets", "trash", "camera-profiles", "Archives"):
        (WORK / sub).mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    env.pop("LYSARKIV_CONTROL", None)
    env.update({
        "LYSARKIV_DATA_DIR": str(WORK / "data"),
        "LYSARKIV_CAMERA_PROFILE_DIRS": str(WORK / "camera-profiles"),
        "LYSARKIV_NO_OPEN": "1",
        "LYSARKIV_PREFERENCES": str(WORK / "preferences"),
        "LYSARKIV_TRASH_DIR": str(WORK / "trash"),
    })
    log = open(out / "app.log", "w")
    child = subprocess.Popen(
        [binary, "--control", control, "--catalog", WORK / "Archives" / "Samples.lysarkiv",
         "--presets-root", WORK / "presets", FOLDER],
        env=env, stdout=subprocess.DEVNULL, stderr=log)
    for _ in range(600):
        if child.poll() is not None:
            raise RuntimeError(f"the app exited: {child.returncode}; see {out / 'app.log'}")
        if (control / "control.json").exists():
            try:
                return child, Client(control), control
            except (OSError, ValueError):
                pass
        time.sleep(0.1)
    raise RuntimeError("the app did not open its control channel")


def index_of_files(client, count):
    files = {}
    for index in range(count):
        client.run("library.select", {"index": index})
        files[client.inspect()["library"]["current"]["file"]] = index
    return files


def ensure_collections(client, files):
    def collection(name):
        return next((row for row in client.inspect()["library"]["collections"]
                     if row["name"] == name), None)

    for name, numbers in COLLECTIONS.items():
        for offset, number in enumerate(numbers):
            client.run("library.select", {"index": files[f"DSCF{number}.RAF"],
                                          "toggle": offset > 0})
        row = collection(name)
        if row is None:
            client.run("library.collection.new", {"name": name, "add": "selection"})
        elif row["kind"] == "collection":
            client.run("library.collection.add", {"collection": row["id"]})
        else:
            raise RuntimeError(f"{name!r} is not a regular collection")
        row = collection(name)
        if row is None or row["photos"] != len(numbers):
            raise RuntimeError(f"{name!r}: expected {len(numbers)} collection members, got {row}")


def apply_culling(client, index, photo):
    """Sets flag, stars and label to SPEC's (absent: none, 0, none). Flags
    and labels toggle, so only what differs is sent; checked afterwards."""
    client.run("library.select", {"index": index})
    want = {"flag": photo.get("flag", "none"), "rating": photo.get("stars", 0),
            "label": photo.get("label")}
    now = client.inspect()["library"]["culling"]
    if now["flag"] != want["flag"]:
        client.run("cull.flag", {"flag": want["flag"]})
    if now["rating"] != want["rating"]:
        client.run("cull.rate", {"stars": want["rating"]})
    if now["label"] != want["label"]:
        # Sending the current label clears it.
        client.run("cull.label", {"label": want["label"] or now["label"]})
    now = client.inspect()["library"]["culling"]
    if {k: now[k] for k in want} != want:
        raise RuntimeError(f"{photo['file']}: culling is {now}, wanted {want}")


def apply_edit(client, photo, film):
    if "wb" in photo:
        client.run("develop.white_balance", {"mode": photo["wb"]})
    if photo.get("set"):
        client.run("develop.set", photo["set"])
    if photo.get("straighten"):
        client.run("crop.toggle")
        client.run("crop.straighten", {"degrees": photo["straighten"]})
        shown = (client.inspect().get("crop") or {}).get("straighten")
        if shown is None or abs(shown - photo["straighten"]) > 0.01:
            raise RuntimeError(f"{photo['file']}: straighten shows {shown}, wanted {photo['straighten']}")
        client.run("crop.done")
        client.settle()
    if "film" in photo:
        look = photo["film"]
        film = None
        for _ in range(100):
            film = client.inspect()["film"]
            if film.get("stocks"):
                break
            time.sleep(0.1)
        (WORK / "film-inspect.json").write_text(json.dumps(film, indent=1))
        def find(kind, name):
            rows = film.get(kind) or []
            for row in rows:
                if row["name"] == name:
                    return row["sha256"]
            matches = [row for row in rows if name.lower() in row["name"].lower()]
            if len(matches) != 1:
                raise RuntimeError(f"{kind}: {name!r} matches {[r['name'] for r in matches]} of {[r['name'] for r in rows]}")
            return matches[0]["sha256"]
        client.run("develop.film.stock", {"sha256": find("stocks", look["stock"])})
        paper = look.get("paper")
        current = (client.inspect()["film"].get("look") or {}).get("paper") or {}
        if paper == "scan":
            client.run("develop.film.paper", {"sha256": "scan"})
        elif paper and current.get("name") != paper:
            film = client.inspect()["film"]
            client.run("develop.film.paper", {"sha256": find("papers", paper)})
        values = {k: v for k, v in look.items() if k not in ("stock", "paper")}
        if values:
            client.run("develop.film.set", values)


def half(png, jpg, size):
    from PIL import Image
    image = Image.open(png).convert("RGB")
    image.resize(size, Image.LANCZOS).save(jpg, quality=88, optimize=True, progressive=True)


def main():
    global WORK, FOLDER
    parser = argparse.ArgumentParser(description="Takes Lysarkiv's README screenshots.")
    parser.add_argument("spec", type=Path, help="samples.json")
    parser.add_argument("out", type=Path, help="folder for the screenshots")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--photos", type=Path, help="folder with the sample RAFs (fresh run)")
    source.add_argument("--existing", action="store_true", help="use the archive already in WORK")
    parser.add_argument("--culling", action="store_true", help="with --existing: apply SPEC's culling")
    parser.add_argument("--work", type=Path, default=WORK, help=f"work folder (default {WORK})")
    parser.add_argument("--binary", default="target/demo/lysarkiv")
    parser.add_argument("--pack", type=Path, help="fresh runs: tar WORK's archive and photos here")
    parser.add_argument("--keep-open", action="store_true")
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--no-export", action="store_true", help="stop after the three screenshots")
    output.add_argument("--grid-only", action="store_true", help="stop after the grid screenshot")
    options = parser.parse_args()
    if options.culling and not options.existing:
        parser.error("--culling needs --existing")
    if options.pack and options.existing:
        parser.error("--pack needs a fresh run")
    if options.pack and options.grid_only:
        parser.error("--pack needs a full set of edits")
    WORK = options.work.resolve()
    FOLDER = WORK / "Photos" / "Sample photos"
    keep_open, existing = options.keep_open, options.existing
    culling, no_export = options.culling, options.no_export
    out = options.out.resolve()
    spec = json.loads(options.spec.read_text())
    pack = os.environ.get("LYSARKIV_FILM_PACK")
    if not pack:
        sys.exit("set LYSARKIV_FILM_PACK to the starter pack ZIP")
    photos = None if existing else options.photos.resolve()
    if photos is not None:
        missing = [p["file"] for p in spec["photos"] if not (photos / p["file"]).is_file()]
        if missing:
            sys.exit(f"not in {photos}: {', '.join(missing)}")
    problem = check_work(WORK, photos, out)
    if problem:
        sys.exit(problem)
    out.mkdir(parents=True, exist_ok=True)
    child, client, control = launch(options.binary, spec, out, photos)
    finished = False
    try:
        started = time.time()
        client.resize(1440, 900)
        inspect = client.settle()
        count = inspect["library"]["photos"]
        assert count == len(spec["photos"]), f"{count} photos in the Library"
        if not client.inspect()["film"].get("stocks"):
            shutil.copy(pack, WORK / "film-starter.zip")
            client.run("film.pack.install", {"path": str(WORK / "film-starter.zip")})
        film = client.inspect()["film"]
        files = index_of_files(client, count)
        by_file = {p["file"]: p for p in spec["photos"]}

        # Culling, then the edits the grid shows.
        for photo in (spec["photos"] if culling or not existing else []):
            apply_culling(client, files[photo["file"]], photo)
        for photo in ([] if existing else spec["photos"]):
            if photo.get("grid_unedited"):
                continue
            client.open(files[photo["file"]])
            apply_edit(client, photo, film)
            client.settle()
            client.grid()

        # Grid.
        client.resize(*GRID["size"])
        client.grid()
        ensure_collections(client, files)
        # Reopen the folder to clear the collection command's status message.
        client.run("library.source", {"kind": "folder", "path": str(FOLDER)})
        client.settle()
        client.run("library.sidebar", {"shown": True, "reveal": True})
        client.run("library.sidebar", {"section": "collections", "expanded": True})
        client.run("library.select", {"index": files[GRID["hero"]]})
        library = client.inspect()["library"]
        if library["photos"] != count or library["selection"] != 1 or (
            library["current"] or {}
        ).get("file") != GRID["hero"]:
            raise RuntimeError("grid must show the sample folder with only DSCF9953.RAF selected")
        half(client.shot("grid"), out / "grid.jpg", GRID["size"])
        if options.grid_only:
            finished = True
            return

        # Develop, with the edit's values in the panel.
        client.resize(*DEVELOP["size"])
        client.open(files[DEVELOP["photo"]])
        half(client.shot("develop"), out / "develop.jpg", DEVELOP["size"])

        # Film: only Histogram and Film open in the panel.
        client.resize(*FILM["size"])
        client.open(files[FILM["photo"]])
        client.run("develop.section", {"section": "all", "expanded": False})
        client.run("develop.section", {"section": "histogram", "expanded": True})
        client.run("develop.section", {"section": "film", "expanded": True})
        client.settle()
        client.call("ui.scroll", {"id": "develop.section.film", "dx": 0, "dy": -540})
        half(client.shot("film"), out / "film.jpg", FILM["size"])
        print("film look:", json.dumps(client.inspect()["film"].get("look")), file=sys.stderr)
        client.run("develop.section", {"section": "all", "expanded": True})

        # Every photo edited, exported for the contact sheet.
        if no_export:
            finished = True
            return
        client.resize(1440, 900)
        exports = out / "exports"
        if exports.exists():
            shutil.rmtree(exports)
        exports.mkdir()
        for photo in ([] if existing else spec["photos"]):
            if photo.get("grid_unedited"):
                client.open(files[photo["file"]])
                apply_edit(client, photo, film)
                client.settle()
        client.grid()
        client.run("library.select_all")
        client.run("export.open")
        client.run("export.choose_folder", {"path": str(exports)})
        client.run("export.start", {"size": "1600", "template": "{original}", "sharpen": "screen",
                                    "sharpen_level": "standard", "metadata_mode": "none"})
        for _ in range(600):
            state = client.settle()["export"]
            if not state["running"] and not state["dialog_open"]:
                break
            time.sleep(0.2)
        written = sorted(exports.rglob("*.jpg"))
        print("exported:", [str(w.relative_to(exports)) for w in written], file=sys.stderr)
        ordered = [next(w for w in written if w.stem.startswith(p["file"][:8])) for p in spec["photos"]]
        subprocess.run([sys.executable, ROOT / "sheet.py", out / "contact-sheet.jpg", "4",
                        *ordered], check=True)
        print(f"done in {time.time() - started:.0f} s", file=sys.stderr)
        finished = True
    finally:
        if keep_open:
            print(f"app left open; control dir {control}", file=sys.stderr)
        else:
            try:
                client.call("app.quit")
            except Exception:
                pass
            try:
                child.wait(timeout=15)
            except subprocess.TimeoutExpired:
                child.kill()
                raise
            if finished and options.pack and child.returncode == 0:
                subprocess.run(["tar", "-cf", options.pack.resolve(), "-C", WORK,
                                "Archives/Samples.lysarkiv", "Photos/Sample photos"], check=True)
                print(f"packed {options.pack}", file=sys.stderr)


if __name__ == "__main__":
    main()
