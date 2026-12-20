#!/bin/sh
# Makes the document fixtures. Run once from anywhere; the outputs are committed.
# Needs ghostscript (ps2pdf), ImageMagick (magick) and python3.
set -eu
cd "$(dirname "$0")"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT

cat > "$T/three.ps" <<'PS'
%!PS
/Helvetica findfont 14 scalefont setfont
72 700 moveto (Linia lease, page one. The flat is at 4 Harbour Row.) show showpage
72 700 moveto (Either side may terminate the lease with two months notice.) show
72 680 moveto (Notice given in March ends the lease in May.) show showpage
72 700 moveto (Page three. Signed by both sides.) show showpage
PS
ps2pdf "$T/three.ps" three-pages.pdf

# a page that is only a picture of words: no text layer
printf '%%!PS\n/Helvetica findfont 28 scalefont setfont\n72 700 moveto (Linia lease, scanned) show showpage\n' > "$T/scan.ps"
gs -q -dSAFER -dBATCH -dNOPAUSE -sDEVICE=pnggray -r50 -o "$T/scan.png" "$T/scan.ps"
magick "$T/scan.png" -strip scan.pdf

printf 'Linia notes\n\nThe ferry leaves at 07:40.\nBring the lease.\n' > notes.txt

python3 -I - <<'PY'
import zipfile
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
def p(inner): return f'<w:p>{inner}</w:p>'
def r(inner): return f'<w:r>{inner}</w:r>'
def t(s): return f'<w:t xml:space="preserve">{s}</w:t>'
def cell(s): return f'<w:tc>{p(r(t(s)))}</w:tc>'
body = (
    p(r(t('Linia lease summary') + '<w:tab/>' + t('draft'))) +
    p(r(t('Rent is due monthly.') + '<w:br/>' + t('Notice is two months.'))) +
    '<w:tbl>' +
    f'<w:tr>{cell("Room")}{cell("Size")}</w:tr>' +
    f'<w:tr>{cell("Kitchen")}{cell("12 m2")}</w:tr>' +
    '</w:tbl>'
)
doc = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W}><w:body>{body}</w:body></w:document>'
types = ('<?xml version="1.0" encoding="UTF-8"?>'
  '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
  '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
  '<Default Extension="xml" ContentType="application/xml"/>'
  '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
  '</Types>')
rels = ('<?xml version="1.0" encoding="UTF-8"?>'
  '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
  '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
  '</Relationships>')
with zipfile.ZipFile('table.docx', 'w', zipfile.ZIP_DEFLATED) as z:
    for name, data in (('[Content_Types].xml', types), ('_rels/.rels', rels), ('word/document.xml', doc)):
        # fixed times so the file is the same on every run
        z.writestr(zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0)), data, zipfile.ZIP_DEFLATED)
PY
ls -l three-pages.pdf scan.pdf table.docx notes.txt

# a PDF that needs a password to open
gs -q -dSAFER -dBATCH -dNOPAUSE -sDEVICE=pdfwrite -sUserPassword=linia -sOwnerPassword=linia-owner -o locked.pdf three-pages.pdf
ls -l locked.pdf

# a PDF whose owner forbids copying its text
gs -q -dSAFER -dBATCH -dNOPAUSE -sDEVICE=pdfwrite -sOwnerPassword=linia-owner -dEncryptionR=3 -dKeyLength=128 -dPermissions=-3904 -o nocopy.pdf three-pages.pdf
ls -l nocopy.pdf

# an encrypted PDF that allows everything, including copying: only an owner password
gs -q -dSAFER -dBATCH -dNOPAUSE -sDEVICE=pdfwrite -sOwnerPassword=linia-owner -dEncryptionR=3 -dKeyLength=128 -dPermissions=-4 -o open-encrypted.pdf three-pages.pdf
ls -l open-encrypted.pdf
