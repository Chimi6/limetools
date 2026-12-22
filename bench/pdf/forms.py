"""Checks what forms.mjs wrote with other programs: pypdf reads the values
back, pdftotext reads them on the flattened pages, qpdf finds the files
sound, and no field is left after flattening. Never shipped.
python3 bench/pdf/forms.py OUT"""
import json, logging, re, subprocess, sys, unicodedata
import pypdf

logging.disable(logging.CRITICAL)
out = sys.argv[1]
squash = lambda s: re.sub(r"\s+", "", unicodedata.normalize("NFKC", s))
values = [0, 0]
shown = [0, 0]
sound = [0, 0]
left = 0
for k, entry in enumerate(json.load(open(f"{out}/list.json"))):
    name = entry["path"].rsplit("/", 1)[1]
    try:
        fields = pypdf.PdfReader(f"{out}/{k}.pdf").get_fields() or {}
    except Exception as e:
        print(f"{name}: pypdf stops with {e!r}")
        continue
    text = squash(subprocess.run(["pdftotext", "-raw", f"{out}/{k}-flat.pdf", "-"], capture_output=True).stdout.decode("utf-8", "replace"))
    for field, kind, value, hidden, comb, *label in [x + [False, False][len(x) - 3 :] if len(x) < 5 else x for x in entry["set"]]:
        found = fields.get(field)
        got = None if found is None else found.get("/V")
        got = got[0] if isinstance(got, list) and got else got
        ok = got is not None and str(got).lstrip("/").strip() == value.strip()
        values[ok] += 1
        if not ok:
            print(f"{name}: {field!r} {kind}: pypdf has {got!r}, not {value!r}")
        if kind in ("text", "dropdown") and not hidden:
            want = squash((label or [value])[0])
            shown[want in text] += 1
            if want not in text:
                print(f"{name}: {field!r} {kind}: {want!r} not in the flattened text")
    if (pypdf.PdfReader(f"{out}/{k}-flat.pdf").get_fields() or {}) or any(
        a.get_object().get("/Subtype") == "/Widget"
        for p in pypdf.PdfReader(f"{out}/{k}-flat.pdf").pages
        for a in p.get("/Annots") or []
    ):
        left += 1
        print(f"{name}: fields left")
    for f in (f"{out}/{k}.pdf", f"{out}/{k}-flat.pdf"):
        r = subprocess.run(["qpdf", "--check", f], capture_output=True)
        ok = r.returncode == 0
        if not ok:
            ok = subprocess.run(["qpdf", "--check", entry["path"]], capture_output=True).returncode != 0
        sound[ok] += 1
        if not ok:
            print(name, r.stderr.decode()[:300])
print(f"values read back {values[1]} of {sum(values)}; shown when flattened {shown[1]} of {sum(shown)}; sound {sound[1]} of {sum(sound)}; {left} files with fields left")
