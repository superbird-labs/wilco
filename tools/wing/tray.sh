#!/bin/sh
# Renders the tray icons (44x44, light wing and "-dark" dark wing) and assets/wing/frames.json:
# the wing flat for "still", and eight small lift/tilt offsets that make a gentle flight loop.
# The same polygon is in desktop/omarchy/superbirdlabs.wilco/wing.js and ui/dropdown/look. Needs ImageMagick.
set -eu
cd "$(dirname "$0")/../.."
P="62.5 129.7 22.3 160.5 22.3 162.8 39 162.8 42.2 158.6 35.5 158.6 58 138.3 60.9 138.3 38.4 167.4 46.8 167.4 66.4 134.3 66.3 129.7"
render() { # name dy rot
  for v in "" "-dark"; do
    fill=white; [ "$v" = "-dark" ] && fill=black
    echo "<svg xmlns='http://www.w3.org/2000/svg' viewBox='17.5 121 54 54'><polygon fill='$fill' transform='translate(0 $2) rotate($3 44.5 148)' points='$P'/></svg>" |
      magick -background none -density 400 svg:- -resize 44x44 "PNG32:assets/wing/tray-$1$v.png"
  done
}
render still 0 0
{
  echo '{"still": {"dy": 0, "rot": 0}'
  for k in 1 2 3 4 5 6 7 8; do
    set -- $(awk -v k="$k" 'BEGIN { a = 6.283185 * k / 8; printf "%.2f %.2f", -2.5 * sin(a), -4 * sin(a - 0.8) }')
    render "$k" "$1" "$2"
    echo ", \"$k\": {\"dy\": $1, \"rot\": $2}"
  done
  echo '}'
} > assets/wing/frames.json
