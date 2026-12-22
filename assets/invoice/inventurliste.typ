// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Vorlage der Inventurliste von ElagER (Typst, https://typst.app/docs),
// Schrift wie die Rechnung, A4 quer. Die Variable `data` enthält alle Angaben
// (Beträge schon deutsch formatiert): `titel`, `firma`, `anschrift`,
// `stichtag`, `benutzer`, `umfang`, `abdeckung`, `regel`, `legende`,
// `kisten` (je Kiste `name`, `summe`, `plaetze`), `summe` (`plaetze`,
// `stueck`, `wert`, `wert_wb`, `wert_ek`, `abdeckung`), `leer`, und
// `data.logo` den Dateinamen des Logos oder none.

#let grey = luma(90)
#let opt(x) = if x == none { "" } else { x }

#set text(font: "Liberation Sans", size: 7.5pt, lang: "de")
#set par(justify: false, leading: 0.5em)
#set page(
  paper: "a4",
  flipped: true,
  margin: (top: 14mm, bottom: 16mm, left: 15mm, right: 15mm),
  footer: context {
    set text(size: 6.5pt, fill: grey)
    line(length: 100%, stroke: 0.4pt + grey)
    grid(
      columns: (1fr, auto),
      [#data.titel · Stichtag #data.stichtag · #data.umfang · erstellt mit ElagER von #data.benutzer],
      [Seite #counter(page).display("1 von 1", both: true)],
    )
  },
)

#grid(
  columns: (1fr, auto),
  column-gutter: 5mm,
  [
    #if data.at("firma", default: none) != none [
      #text(size: 12pt, weight: "bold", data.firma) \
    ]
    #if data.at("anschrift", default: none) != none [
      #text(fill: grey, data.anschrift)
    ]
  ],
  if data.at("logo", default: none) != none {
    block(width: 50mm, height: 16mm, align(right + top, image(data.logo, width: 100%, height: 100%, fit: "contain")))
  },
)

#v(4mm)
#text(size: 15pt, weight: "bold", data.titel)
#v(2mm)

#grid(
  columns: (32mm, 1fr),
  column-gutter: 1em,
  row-gutter: 0.6em,
  [*Stichtag*], data.stichtag,
  [*Erstellt von*], data.benutzer,
  [*Umfang*], data.umfang,
  [*Abdeckung*], data.abdeckung,
  [*Lagerwert*], [*#data.summe.wert*],
  [*Wert Wiederbeschaffung*], data.summe.wert_wb,
  [*Wert Einkauf*], data.summe.wert_ek,
  [*Bewertung*], text(fill: grey, data.regel),
)

#v(4mm)

#let spalten = (13mm, 1fr, 13mm, 19mm, 30mm, 24mm, 16mm, 7mm, 20mm, 20mm, 20mm, 16mm)
#let n = spalten.len()
#let rechts = (2, 3, 8, 9, 10)

#let platz(p) = (
  p.fach,
  [#p.bauteil#if p.variante != "" [ \ #text(fill: grey, p.variante)]#if p.at("bemerkung", default: none) != none [ \ #text(size: 6.5pt, fill: grey, p.bemerkung)]],
  p.menge,
  p.preis,
  if p.ohne_preis { text(fill: rgb(150, 90, 0), p.quelle) } else { p.quelle },
  p.bestellnr,
  p.preis_datum,
  if p.vt [*VT*] else [],
  p.wert,
  p.wert_wb,
  p.wert_ek,
  p.inventur,
)

#let summe(titel, s) = (
  table.cell(colspan: 2)[*#titel*],
  [*#s.stueck*],
  table.cell(colspan: 5, text(fill: grey)[#s.abdeckung der Stück bepreist]),
  [*#s.wert*],
  [*#s.wert_wb*],
  [*#s.wert_ek*],
  [],
)

#if data.leer [
  Keine Lagerplätze für diese Auswahl.
] else {
  table(
    columns: spalten,
    stroke: none,
    inset: (x, _) => (left: if x == n - 1 { 8pt } else { 3pt }, right: 3pt, y: 3pt),
    align: (x, _) => if rechts.contains(x) { right } else { left },
    table.header(
      repeat: true,
      [*Fach*], [*Bauteil / Variante*], [*Menge*], [*Stückpreis*], [*Preisquelle*], [*Bestellnr.*], [*Preisstand*], [*VT*],
      [*Wert*], [*Wert Wieder\u{AD}beschaffung*], [*Wert Einkauf*], [*Letzte Inventur*],
      table.hline(stroke: 0.6pt),
    ),
    ..data.kisten.map(k => (
      table.cell(colspan: n, fill: luma(235), inset: (x: 3pt, y: 4pt))[*#k.name*],
      ..k.plaetze.map(platz).flatten(),
      table.hline(stroke: 0.3pt + grey),
      ..summe("Summe " + k.name, k.summe),
    )).flatten(),
    table.hline(stroke: 0.8pt),
    ..summe("Gesamt", data.summe),
  )
}

#block(breakable: false, {
  v(4mm)
  text(fill: grey, data.legende)
  linebreak()
  text(fill: grey, [WB: Angebot hinter dem Wert Wiederbeschaffung, wenn der Wert aus dem eigenen Einkaufspreis der Variante kommt.])
  v(14mm)
  grid(
    columns: (80mm, 20mm, 80mm),
    [#line(length: 100%, stroke: 0.4pt) Ort, Datum],
    [],
    [#line(length: 100%, stroke: 0.4pt) Unterschrift],
  )
})
