// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Vorlage für Eigenbeleg und Einlagebeleg von ElageR (Typst,
// https://typst.app/docs), Schrift und Kopf wie die Rechnung.
//
// Anpassen: diese Datei als `vorlage/eigenbeleg.typ` in den Rechnungsordner
// des Servers kopieren und dort ändern; ElageR nimmt dann sie statt der
// eingebauten. Die Variable `data` enthält alle Angaben (Beträge schon deutsch
// formatiert): `titel` (Eigenbeleg oder Einlagebeleg), `nummer`, `datum`,
// `erstellt`, `ersteller`, `betrieb`, `partner_titel`, `partner` (Zeilen),
// `grund`, `projekt`, `zahlungsart`, `buchungsfall`, `positionen`, `summe`,
// `einlage` (true beim Einlagebeleg), `hinweis`, `anhaenge` (Dateinamen),
// `data.logo` den Dateinamen des Logos oder none.

#let s = data.betrieb
#let grey = luma(90)
#let lines(..xs) = xs.pos().filter(x => x != none and x.trim() != "").join(linebreak())

#set text(font: "Liberation Sans", size: 9.5pt, lang: "de")
#set par(justify: false, leading: 0.6em)
#set page(
  paper: "a4",
  margin: (top: 20mm, bottom: 25mm, left: 25mm, right: 20mm),
  footer: context {
    set text(size: 7pt, fill: grey)
    line(length: 100%, stroke: 0.4pt + grey)
    grid(
      columns: (1fr, auto),
      [#data.titel #data.nummer · erstellt mit ElageR am #data.erstellt],
      [Seite #counter(page).display("1 von 1", both: true)],
    )
  },
)

#grid(
  columns: (1fr, auto),
  column-gutter: 5mm,
  [
    #text(size: 14pt, weight: "bold", s.name) \
    #text(fill: grey, lines(s.zusatz, s.strasse, s.plz + " " + s.ort))
  ],
  if data.at("logo", default: none) != none {
    block(width: 60mm, height: 20mm, align(right + top, image(data.logo, width: 100%, height: 100%, fit: "contain")))
  },
)

#v(10mm)
#text(size: 16pt, weight: "bold", data.titel + " " + data.nummer)
#v(4mm)

#grid(
  columns: (45mm, 1fr),
  column-gutter: 1em,
  row-gutter: 0.7em,
  [*#data.partner_titel*], lines(..data.partner),
  [*Datum der Ausgabe*], data.datum,
  ..if data.at("grund", default: none) != none { ([*Grund (Originalbeleg fehlt)*], data.grund) },
  ..if data.at("projekt", default: none) != none { ([*Projekt*], data.projekt) },
  [*Buchungsfall*], data.buchungsfall,
  [*Zahlung*], data.zahlungsart,
)

#v(6mm)

#let spalten = if data.einlage { (8mm, 1fr, 32mm, 16mm, 22mm, 22mm) } else { (8mm, 1fr, 18mm, 24mm, 24mm) }
#let letzte = spalten.len() - 1
#let zeile(p) = if data.einlage {
  (str(p.nr), p.bezeichnung, lines(p.at("verkaeufer", default: none), p.at("kaufdatum", default: none)), p.menge, p.einzelpreis, p.gesamt)
} else {
  (str(p.nr), p.bezeichnung, p.menge, p.einzelpreis, p.gesamt)
}
#table(
  columns: spalten,
  stroke: none,
  inset: (x, _) => (left: 4pt, right: if x == letzte { 0pt } else { 4pt }, y: 5pt),
  align: if data.einlage { (right, left, left, right, right, right) } else { (right, left, right, right, right) },
  table.header(
    repeat: true,
    ..if data.einlage {
      ([*Pos.*], [*Bezeichnung*], [*Gekauft bei / am*], [*Menge*], [*Wert je Stück*], [*Wert*])
    } else {
      ([*Pos.*], [*Bezeichnung*], [*Menge*], [*Einzelpreis*], [*Gesamt*])
    },
  ),
  table.hline(stroke: 0.6pt),
  ..data.positionen.map(zeile).flatten(),
)
#block(breakable: false, {
  line(length: 100%, stroke: 0.6pt)
  v(0.4em)
  align(right, grid(
    columns: (auto, 3.2cm),
    column-gutter: 1em,
    align: (left, right),
    [*Summe (brutto)*], [*#data.summe*],
  ))
  v(6mm)
  if data.at("hinweis", default: none) != none [
    #data.hinweis
    #v(0.4em)
  ]
  if data.anhaenge.len() > 0 [
    Anlagen: #data.anhaenge.join(", ")
    #v(0.4em)
  ]
  text(fill: grey, [Erstellt am #data.erstellt von #data.ersteller.])
  v(18mm)
  grid(
    columns: (80mm, 1fr),
    [#line(length: 100%, stroke: 0.4pt) Ort, Datum],
    [#line(length: 70mm, stroke: 0.4pt) Unterschrift],
  )
})
