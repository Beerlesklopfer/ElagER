// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Rechnungsvorlage von ElageR (Typst, https://typst.app/docs).
//
// Anpassen: diese Datei als `vorlage/rechnung.typ` in den Rechnungsordner des
// Servers kopieren und dort ändern; ElageR nimmt dann sie statt der eingebauten.
// Die Variable `data` enthält alle Angaben der Rechnung (Beträge schon deutsch
// formatiert), `data.logo` den Dateinamen des Logos oder none. Titel, Autor und
// die angehängte E-Rechnung (factur-x.xml) setzt ElageR selbst – nicht entfernen
// lässt sie sich deshalb auch nicht. Die Pflichtangaben nach § 14 Abs. 4 UStG
// (Name und Anschrift beider Seiten, Steuernummer oder USt-IdNr., Datum,
// Rechnungsnummer, Menge und Art, Leistungsdatum, Entgelt, Steuerhinweis)
// müssen auf der Rechnung bleiben.

#let s = data.verkaeufer
#let k = data.kaeufer
#let grey = luma(90)
#let lines(..xs) = xs.pos().filter(x => x != none and x.trim() != "").join(linebreak())

#set page(
  paper: "a4",
  margin: (top: 2cm, bottom: 3.2cm, left: 2.4cm, right: 2cm),
  footer: context {
    set text(size: 7pt, fill: grey)
    line(length: 100%, stroke: 0.4pt + grey)
    grid(
      columns: (1fr, 1fr, 1fr),
      column-gutter: 0.5cm,
      lines(s.name, s.zusatz, s.strasse, s.plz + " " + s.ort),
      lines(
        if s.telefon != "" { "Tel. " + s.telefon },
        s.email,
        s.web,
        if s.steuernummer != "" { "Steuernummer " + s.steuernummer },
        if s.ustidnr != "" { "USt-IdNr. " + s.ustidnr },
      ),
      data.banken.map(b => lines(
        b.name,
        if b.iban != "" { "IBAN " + b.iban },
        if b.bic != "" { "BIC " + b.bic },
      )).join(parbreak()),
    )
    align(right, [Seite #counter(page).display("1 von 1", both: true)])
  },
)
#set text(font: "DejaVu Sans", size: 9pt, lang: "de")
#set par(justify: false, leading: 0.55em)

// Kopf: Absender und Logo
#grid(
  columns: (1fr, auto),
  [
    #text(size: 13pt, weight: "bold", s.name) \
    #lines(s.zusatz, s.strasse, s.plz + " " + s.ort)
  ],
  if data.at("logo", default: none) != none { image(data.logo, height: 2.2cm) },
)

#v(1.2cm)

// Anschrift und Rechnungsangaben
#grid(
  columns: (8.5cm, 1fr),
  [
    #text(size: 6.5pt, fill: grey)[#s.name · #s.strasse · #s.plz #s.ort]
    #v(-0.6em)
    #line(length: 8cm, stroke: 0.3pt + grey)
    #lines(k.name, k.zusatz, k.strasse, k.plz + " " + k.ort, if k.land != "DE" { k.land })
    #if k.ustidnr != "" [ \ USt-IdNr. #k.ustidnr ]
  ],
  align(right, grid(
    columns: (auto, auto),
    column-gutter: 0.6em,
    row-gutter: 0.55em,
    align: (left, right),
    [#data.art Nr.], [*#data.nummer*],
    [Datum], data.datum,
    if data.leistung_zeitraum [Leistungszeitraum] else [Leistungsdatum], data.leistung,
    ..if data.faellig != none { ([Fällig am], data.faellig) },
    ..if data.bezug != none { ([zu Rechnung], [#data.bezug.nummer vom #data.bezug.datum]) },
  )),
)

#v(1.2cm)
#text(size: 14pt, weight: "bold", data.art + " " + data.nummer)
#v(0.4cm)

// Positionen
#table(
  columns: (auto, 1fr, auto, auto, auto, auto),
  stroke: none,
  inset: (x: 4pt, y: 5pt),
  align: (right, left, right, left, right, right),
  table.header(
    [*Nr.*], [*Bezeichnung*], [*Menge*], [*Einheit*], [*Einzelpreis*], [*Gesamt*],
  ),
  table.hline(stroke: 0.6pt),
  ..data.positionen.map(p => (
    str(p.nr),
    if p.beschreibung != "" [#p.bezeichnung \ #text(size: 7.5pt, fill: grey, p.beschreibung)] else [#p.bezeichnung],
    p.menge,
    p.einheit_text,
    p.einzelpreis,
    p.gesamt,
  )).flatten(),
  table.hline(stroke: 0.6pt),
)

// Summen
#align(right, grid(
  columns: (auto, 3.2cm),
  column-gutter: 1em,
  row-gutter: 0.6em,
  align: (left, right),
  ..if data.kleinunternehmer {
    ([*Gesamtbetrag*], [*#data.brutto*])
  } else {
    (
      ([Summe netto], data.netto),
      ..data.gruppen.map(g => ([USt #g.satz % auf #g.basis], g.steuer)),
      ([*Gesamtbetrag*], [*#data.brutto*]),
    ).flatten()
  },
))

#v(0.8cm)
#for h in data.hinweise [
  #h \
]
#if data.zahlung != none [
  #v(0.3cm)
  #data.zahlung
]
#let konten = data.banken.filter(b => b.iban != "")
#if konten.len() > 0 and not data.storno [
  #v(0.3cm)
  #if konten.len() == 1 [Bankverbindung:] else [Bankverbindungen:]
  #for b in konten [
    \ #b.name IBAN #b.iban #if b.bic != "" [BIC #b.bic] #if b.inhaber != "" [(Inhaber #b.inhaber)]
  ]
]
