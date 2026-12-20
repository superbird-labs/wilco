# The face set

119 night-pen portraits that give any model a face, in seven groups: Townsfolk, Drifters and bounty
hunters, Spacers, Machines, Animals, Creatures, Vehicles and things. Each one is `<id>-portrait.webp`
(512px) and `<id>-face.webp` (the small crop shown at 20-32px).

`prompts.json` holds, for every picture, its group, subject, character line and the exact prompt,
style text, model, aspect and style reference it was made with. Use them as they are with any
picture model to make your own versions, or write new ones in the same shape.

## Making more

`tools/faces/faces.py` makes them the way these were made, with OpenRouter
(`google/gemini-nano-banana-3`) and a crew portrait as the style reference:

    python3 -I tools/faces/faces.py gen <id>        # a new take; never overwrites one
    python3 -I tools/faces/faces.py build <sheet> <px>

It reads `OPENROUTER_TOKEN` from `~/.env`. New subjects go in `tools/faces/subjects.json`.
Each take is then mapped to the red and black palette, so any picture model works as long as its
output goes through the same map.

Any picture model works, including Wilco's own Draw: paste a `prompt` from `prompts.json` into Draw
(it cannot match the reference image, so expect a looser likeness). `faces.py build` wants takes made by
`gen`, so for a Draw output run the palette map by hand, from `tools/faces`:

    magick drawn.png -resize 1024x1024^ -gravity center -extent 1024x1024 \
      -colorspace gray -sigmoidal-contrast 9,35% -colorspace sRGB -type TrueColor \
      \( -size 1x90 gradient:#120E0C-#5A1A14 -size 1x70 gradient:#5A1A14-#D8352B \
         -size 1x96 gradient:#D8352B-#FCEFEA -append -rotate -90 \) -clut mapped.png

then crop and resize it like `faces.py build` does (512 px portrait, 128 px face). The prompts are kept
in this one file, `prompts.json`, grouped by `category`.

The rules the set keeps: the plain starry night sky behind, no text or letters, no weapons, nothing
grim or creepy, no real or famous characters, and at most one aircraft (the red jet).

`../../set.js` lists the set for the app. After adding or changing a picture in `prompts.json`,
rebuild it (from `ui/dropdown/look`) with:

    node -e "const fs=require('fs');const p=JSON.parse(fs.readFileSync('art/set/prompts.json','utf8'));const h=fs.readFileSync('set.js','utf8').split('export const SET')[0];fs.writeFileSync('set.js',h+'export const SET = [\\n'+p.map(x=>'  '+JSON.stringify({id:x.id,category:x.category,subject:x.subject,line:x.character_line})).join(',\\n')+',\\n];\\n')"

New faces are chosen by hand only: `PICKS` in `crew.js` stays the first 119 so no model's face moves.
