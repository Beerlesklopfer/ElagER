// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Bestellvorlage von ElagER (Typst, https://typst.app/docs), Briefbogen nach
// DIN 5008 Form B wie die Rechnung.
//
// Anpassen: diese Datei als `vorlage/bestellung.typ` in den Rechnungsordner
// des Servers kopieren und dort ändern; ElagER nimmt dann sie statt der
// eingebauten. Die Variable `data` enthält alle Angaben der Bestellung (Beträge
// schon deutsch formatiert), `data.logo` den Dateinamen des Logos oder none.
// `data.verkaeufer` ist der eigene Betrieb (Absender und Lieferanschrift),
// `data.lieferant` der Empfänger. Schrift ist Liberation Sans. Preise stehen
// so da, wie sie im Angebot des Lieferanten gespeichert sind (ohne
// Steuerangaben).

#let s = data.verkaeufer
#let l = data.lieferant
#let grey = luma(90)
#let lines(..xs) = xs.pos().filter(x => x != none and x.trim() != "").join(linebreak())

#set text(font: "Liberation Sans", size: 9.5pt, lang: "de")
#set par(justify: false, leading: 0.6em)

// DIN 5008 Form B (alle Maße ab der linken oberen Blattecke)
#let rand-links = 25mm
#let rand-rechts = 20mm
#let feld-x = 20mm
#let feld-y = 45mm
#let feld-b = 85mm
#let feld-h = 45mm
#let info-x = 125mm
#let inhalt-y = 98.5mm
#let rand-oben = 25mm

#let kopf = block(width: 210mm - rand-links - rand-rechts, height: 30mm, grid(
  columns: (1fr, auto),
  column-gutter: 5mm,
  [
    #text(size: 14pt, weight: "bold", s.name) \
    #text(fill: grey, lines(s.zusatz, s.strasse, s.plz + " " + s.ort))
  ],
  if data.at("logo", default: none) != none {
    block(width: 70mm, height: 25mm, align(right + top, image(data.logo, width: 100%, height: 100%, fit: "contain")))
  },
))

#let anschrift = block(width: feld-b, height: feld-h, inset: (left: 5mm, right: 3mm), {
  place(top + left, dy: 9mm, block(width: 100%, {
    text(size: 6.5pt, fill: grey, [#s.name · #s.strasse · #s.plz #s.ort])
    v(-3pt)
    line(length: 100%, stroke: 0.3pt + grey)
  }))
  place(top + left, dy: 17.7mm, block(width: 100%, text(size: 10pt, lines(
    l.name,
    l.zusatz,
    l.strasse,
    l.plz + " " + l.ort,
    data.at("lieferant_land", default: none),
  ))))
})

#let info = block(width: 210mm - info-x - rand-rechts, text(size: 9pt, grid(
  columns: (auto, 1fr),
  column-gutter: 0.6em,
  row-gutter: 0.6em,
  align: (left, right),
  [Bestellung Nr.], [*#data.nummer*],
  [Datum], data.datum,
  ..if data.kundennr != none { ([Unsere Kundennr.], data.kundennr) },
)))

#let marke(y) = place(top + left, dx: 4mm, dy: y, line(length: 5mm, stroke: 0.3pt + grey))

#set page(
  paper: "a4",
  margin: (top: rand-oben, bottom: 30mm, left: rand-links, right: rand-rechts),
  background: context if here().page() == 1 {
    place(top + left, dx: rand-links, dy: 12mm, kopf)
    place(top + left, dx: feld-x, dy: feld-y, anschrift)
    place(top + left, dx: info-x, dy: feld-y, info)
    marke(105mm)
    marke(148.5mm)
    marke(210mm)
  },
  header: context if here().page() > 1 {
    set text(size: 8pt, fill: grey)
    grid(
      columns: (1fr, auto),
      s.name, [Bestellung #data.nummer vom #data.datum],
    )
    v(-4pt)
    line(length: 100%, stroke: 0.3pt + grey)
  },
  footer: context {
    set text(size: 7pt, fill: grey)
    line(length: 100%, stroke: 0.4pt + grey)
    let konten = data.banken.filter(b => b.iban != "")
    let n = calc.min(konten.len(), 2)
    grid(
      columns: (1fr,) + (auto,) * n,
      column-gutter: 8mm,
      lines(
        s.name + if s.zusatz != "" { ", " + s.zusatz },
        s.strasse + " · " + s.plz + " " + s.ort,
        (if s.telefon != "" { "Tel. " + s.telefon }, s.email, s.web).filter(x => x != none and x != "").join(" · "),
      ),
      ..konten.slice(0, n).map(b => lines(
        b.name,
        "IBAN " + b.iban.replace(" ", "\u{a0}"),
        if b.bic != "" { "BIC " + b.bic },
      )),
    )
    align(right, [Seite #counter(page).display("1 von 1", both: true)])
  },
)

#v(inhalt-y - rand-oben)

#text(size: 14pt, weight: "bold", "Bestellung " + data.nummer)
#if data.at("ansprechpartner", default: none) != none [
  #v(-0.3em)
  Ihr Ansprechpartner: #data.ansprechpartner
]
#v(0.5em)
Hiermit bestellen wir zur Lieferung an:
#v(-0.2em)
#pad(left: 1em, lines(data.lieferanschrift.name, data.lieferanschrift.zusatz, data.lieferanschrift.strasse, data.lieferanschrift.plz + " " + data.lieferanschrift.ort))
#v(0.3em)

// Positionen; Preise nur, wenn das Angebot einen hat
#let spalten = (8mm, 30mm, 1fr, 22mm, 22mm, 22mm)
#let letzte = spalten.len() - 1
#let zeile(p) = (
  str(p.nr),
  p.artikelnr,
  if p.beschreibung != "" [#p.bezeichnung \ #text(size: 8pt, fill: grey, p.beschreibung)] else [#p.bezeichnung],
  [#p.menge #text(size: 8pt, fill: grey, p.einheit)],
  if p.einzelpreis != none { p.einzelpreis } else { "" },
  if p.gesamt != none { p.gesamt } else { "" },
)
#table(
  columns: spalten,
  stroke: none,
  inset: (x, _) => (left: 4pt, right: if x == letzte { 0pt } else { 4pt }, y: 5pt),
  align: (right, left, left, right, right, right),
  table.header(repeat: true, [*Pos.*], [*Art.-Nr.*], [*Bezeichnung*], [*Menge*], [*Preis laut Angebot*], [*Gesamt*]),
  table.hline(stroke: 0.6pt),
  ..data.positionen.map(zeile).flatten(),
)
#block(breakable: false, {
  line(length: 100%, stroke: 0.6pt)
  v(0.4em)
  if data.summe != none {
    align(right, grid(
      columns: (auto, 3.2cm),
      column-gutter: 1em,
      align: (left, right),
      [*#data.summe_text*], [*#data.summe*],
    ))
  }
  v(0.8cm)
  if data.bemerkung != none [
    #data.bemerkung
    #v(0.4em)
  ]
  [Bitte bestätigen Sie die Bestellung unter Angabe der Bestellnummer #data.nummer.]
})
