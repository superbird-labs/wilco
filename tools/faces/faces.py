# Wilco Library faces: night-pen portraits via OpenRouter, mapped to the red/black CLUT.
# Subjects live in subjects.json: {id, category, subject, character_line, scene, ref: person|thing, crop: [cx, cy, side], take?}
# usage: python3 -I faces.py gen <id> [<id>...]     one new take per id (raw/<id>-<n>.png + .json), never overwrites
#        python3 -I faces.py build <sheet.png> <px>  maps the chosen take of each id (default: latest), crops,
#                                                    prompts.json, a portrait sheet at <px> per cell and <sheet>-32.png of faces
import base64, json, os, subprocess, sys, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
RAW, OUT = f"{HERE}/raw", f"{HERE}/out"
MODEL, ASPECT = "google/gemini-nano-banana-3", "1:1"
ART = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../ui/dropdown/look/art")
REFS = {"person": f"{ART}/crew-qwen36.webp", "thing": f"{ART}/crew-omni.webp"}
STYLE = ("Match the reference image's style exactly: a hand-inked pen illustration, dense cross-hatching, "
         "only three colours: near-black #120E0C ground, warm cream-white highlights, and one red #D8352B with its darker shades. "
         "A character portrait from a space-western world. "
         "Background: only a plain near-black night sky with small scattered stars, exactly like the reference; "
         "no town, no buildings, no landscape, no horizon scenery; at most a hint of dark ground or the thing the subject rests on. "
         "Square portrait, the subject's head or face large in the upper middle of the frame, chest-up or the whole small subject, "
         "late-90s anime film framing. "
         "Tone: cool and stylish, a jazz-age space-western crew with relaxed confidence and a little wit, people you would want on your crew; "
         "clean and well-kept, never grimy, grim, menacing, creepy or post-apocalyptic; no guns or weapons, no ammunition belts, no wasteland. "
         "Keep the head (or the front of an object) centred left to right, its middle about a third of the way down the picture. "
         "No text, no letters, no numbers, no logos, no signatures; no border, frame or margin: the art runs to every edge. ")
SUBJECTS = json.load(open(f"{HERE}/subjects.json"))
BY_ID = {s["id"]: s for s in SUBJECTS}
assert len(BY_ID) == len(SUBJECTS), "duplicate id"
FONT = subprocess.run(["fc-match", "-f", "%{file}", "sans"], capture_output=True, text=True).stdout
CLUT = ["-colorspace", "gray", "-sigmoidal-contrast", "9,35%", "-colorspace", "sRGB", "-type", "TrueColor",
        "(", "-size", "1x90", "gradient:#120E0C-#5A1A14", "-size", "1x70", "gradient:#5A1A14-#D8352B",
        "-size", "1x96", "gradient:#D8352B-#FCEFEA", "-append", "-rotate", "-90", ")", "-clut"]

def token():
    for line in open(os.path.expanduser("~/.env")):
        k, _, v = line.strip().partition("=")
        if k.removeprefix("export ").strip() == "OPENROUTER_TOKEN":
            return v.strip().strip('"').strip("'")
    sys.exit("OPENROUTER_TOKEN not found in ~/.env")

def takes(id):
    return sorted((f for f in os.listdir(RAW) if f.startswith(id + "-") and f[len(id) + 1:-4].isdigit() and f.endswith(".png")),
                  key=lambda f: int(f[len(id) + 1:-4]))

def gen(id, key):
    s = BY_ID[id]
    out = f"{RAW}/{id}-{len(takes(id)) + 1}.png"
    ref = REFS[s["ref"]]
    prompt = STYLE + "Subject: " + s["scene"]
    body = {"model": MODEL, "modalities": ["image", "text"], "image_config": {"aspect_ratio": ASPECT},
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": prompt},
                {"type": "image_url", "image_url": {"url": "data:image/webp;base64," + base64.b64encode(open(ref, "rb").read()).decode()}}]}]}
    req = urllib.request.Request("https://openrouter.ai/api/v1/chat/completions", json.dumps(body).encode(),
                                 {"Authorization": "Bearer " + key, "Content-Type": "application/json"})
    d = json.load(urllib.request.urlopen(req, timeout=300))
    imgs = d["choices"][0]["message"].get("images") or []
    if not imgs:
        return print(id, "no image:", json.dumps(d)[:400])
    with open(out, "xb") as f:  # x: never overwrite
        f.write(base64.b64decode(imgs[0]["image_url"]["url"].split(",", 1)[1]))
    with open(out[:-4] + ".json", "x") as f:
        json.dump({"prompt": prompt, "model": MODEL, "aspect": ASPECT, "style": STYLE, "reference": ref}, f, indent=1)
    print(out)

def magick(*a):
    subprocess.run(["magick", *a], check=True, timeout=300)

def grid(lib, path, px, suffix, label):
    rows, cats = [], list(dict.fromkeys(e["category"] for e in lib))
    for c in cats:
        cells = [f"{OUT}/{e['id']}-{suffix}.webp" for e in lib if e["category"] == c]
        rows += ["(", *cells, "-resize", f"{px}x{px}", "+append"]
        if label:
            rows += ["-font", FONT, "-pointsize", "20", "-gravity", "west", "label:" + c, "-append"]
        rows += [")"]
    magick("-background", "#120E0C", "-fill", "#FCEFEA", *rows, "-gravity", "west", "-append",
           "-bordercolor", "#120E0C", "-border", "8", path)

def build(sheet, px):
    os.makedirs(OUT, exist_ok=True)
    lib = []
    for s in SUBJECTS:
        id, t = s["id"], takes(s["id"])
        if not t:
            print("missing", id); continue
        take = s.get("take") or t[-1]
        raw = f"{RAW}/{take}"
        meta = json.load(open(raw[:-4] + ".json"))
        mapped = f"{RAW}/{take[:-4]}-np.png"
        if not os.path.exists(mapped):
            magick(raw, "-resize", "1024x1024^", "-gravity", "center", "-extent", "1024x1024", *CLUT, mapped)
        portrait, face = f"{OUT}/{id}-portrait.webp", f"{OUT}/{id}-face.webp"
        if not os.path.exists(portrait):  # never overwrite: to redo, move the old one to rejected/
            magick(mapped, "-resize", "512x512", "-quality", "82", portrait)
        cx, cy, side = s["crop"]
        n = round(1024 * side); x = round(1024 * cx - n / 2); y = round(1024 * cy - n / 2)
        x, y = max(0, min(x, 1024 - n)), max(0, min(y, 1024 - n))
        if not os.path.exists(face):
            magick(mapped, "-crop", f"{n}x{n}+{x}+{y}", "+repage", "-resize", "128x128", "-quality", "82", face)
        lib.append({"id": id, "category": s["category"], "subject": s["subject"], "character_line": s["character_line"],
                    "take": take, "prompt": meta["prompt"], "style": meta["style"], "model": meta["model"],
                    "aspect": meta["aspect"], "reference": meta["reference"]})
    with open(f"{HERE}/prompts.json", "w") as f:
        json.dump(lib, f, indent=1)
    grid(lib, f"{HERE}/{sheet}", px, "portrait", True)
    grid(lib, f"{HERE}/{sheet[:-4]}-32.png", 32, "face", False)
    print(f"{HERE}/{sheet}", len(lib), "faces")

if __name__ == "__main__":
    os.makedirs(RAW, exist_ok=True)
    if sys.argv[1] == "gen":
        key = token()
        for id in sys.argv[2:]:
            try:
                gen(id, key)
            except Exception as e:  # keep going; never include the key in output
                print(id, "failed:", type(e).__name__, str(e)[:200])
    else:
        build(sys.argv[2], int(sys.argv[3]))
