// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Vorlage der Auftragsbestätigung an Kunden von ElagER (Typst,
// https://typst.app/docs), Briefbogen nach DIN 5008 Form B wie Angebot und
// Rechnung.
//
// Anpassen: diese Datei als `vorlage/auftragsbestaetigung.typ` in den
// Rechnungsordner des Servers kopieren und dort ändern; ElagER nimmt dann sie
// statt der eingebauten. Die Variable `data` enthält alle Angaben der
// Auftragsbestätigung (Beträge schon deutsch formatiert), `data.logo` den
// Dateinamen des Logos oder none. Eigene Felder: `data.angebot` (Nummer des
// Angebots oder none), `data.bestellung` (Bestellnummer des Kunden und
// `data.bestelldatum`), `data.liefertermin`, `data.anzahlung` (Text oder none),
// `data.abweichungen` (true, wenn Positionen vom Angebot abweichen),
// `data.entfallen` (Positionen des Angebots, die nicht bestätigt werden), je
// Position `p.liefertermin` und `p.abweichung` (Text oder none) und
// `data.schluss`. Schrift ist Liberation Sans. Eine Auftragsbestätigung ist
// keine Rechnung: kein PDF/A-3, keine E-Rechnung, keine Buchung.

#let s = data.verkaeufer
#let k = data.kaeufer
#let grey = luma(90)
#let lines(..xs) = xs.pos().filter(x => x != none and x.trim() != "").join(linebreak())

#set text(font: "Liberation Sans", size: 9.5pt, lang: "de")
#set par(justify: false, leading: 0.6em)

// DIN 5008 Form B (alle Maße ab der linken oberen Blattecke)
#let rand-links = 25mm
#let rand-rechts = 20mm
#let feld-x = 20mm          // Anschriftfeld 85 × 45 mm
#let feld-y = 45mm
#let feld-b = 85mm
#let feld-h = 45mm
#let info-x = 125mm         // Informationsblock
#let inhalt-y = 98.5mm      // Beginn des Inhalts auf Seite 1
#let rand-oben = 25mm       // ab Seite 2

// Kopf auf Seite 1: Name und Anschrift links, Logo rechts – alles in den 45 mm
// über dem Anschriftfeld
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

// Anschriftfeld: Rücksendeangabe oben, darunter bis zu 6 Zeilen Anschrift
#let anschrift = block(width: feld-b, height: feld-h, inset: (left: 5mm, right: 3mm), {
  place(top + left, dy: 9mm, block(width: 100%, {
    text(size: 6.5pt, fill: grey, [#s.name · #s.strasse · #s.plz #s.ort])
    v(-3pt)
    line(length: 100%, stroke: 0.3pt + grey)
  }))
  place(top + left, dy: 17.7mm, block(width: 100%, text(size: 10pt, lines(
    k.name,
    k.zusatz,
    k.strasse,
    k.plz + " " + k.ort,
    // Ausland: Landesname in Großbuchstaben (DIN 5008)
    data.at("kaeufer_land", default: none),
  ))))
})

// Informationsblock rechts, oben bündig mit dem Anschriftfeld
#let info = block(width: 210mm - info-x - rand-rechts, text(size: 9pt, grid(
  columns: (auto, 1fr),
  column-gutter: 0.6em,
  row-gutter: 0.6em,
  align: (left, right),
  [Auftragsbest. Nr.], [*#data.nummer*],
  [Datum], data.datum,
  ..if data.at("bestellung", default: none) != none { ([Ihre Bestellung], data.bestellung) },
  ..if data.at("bestelldatum", default: none) != none { ([vom], data.bestelldatum) },
  ..if data.at("angebot", default: none) != none { ([Unser Angebot], data.angebot) },
  ..if data.kundennr != none { ([Kundennr.], data.kundennr) },
  ..if k.ustidnr != "" { ([Ihre USt-IdNr.], k.ustidnr) },
  ..if data.at("liefertermin", default: none) != none { ([Liefertermin], [*#data.liefertermin*]) },
)))

// Falzmarken (105 mm, 210 mm) und Lochmarke (148,5 mm) am linken Rand
#let marke(y) = place(top + left, dx: 4mm, dy: y, line(length: 5mm, stroke: 0.3pt + grey))

#set page(
  paper: "a4",
  margin: (top: rand-oben, bottom: 36mm, left: rand-links, right: rand-rechts),
  // Seite 1: Kopf, Anschriftfeld, Informationsblock und Marken an festen Stellen
  background: context if here().page() == 1 {
    place(top + left, dx: rand-links, dy: 12mm, kopf)
    place(top + left, dx: feld-x, dy: feld-y, anschrift)
    place(top + left, dx: info-x, dy: feld-y, info)
    marke(105mm)
    marke(148.5mm)
    marke(210mm)
  },
  // ab Seite 2 nur ein schmaler Kopf
  header: context if here().page() > 1 {
    set text(size: 8pt, fill: grey)
    grid(
      columns: (1fr, auto),
      s.name, [#data.art #data.nummer vom #data.datum],
    )
    v(-4pt)
    line(length: 100%, stroke: 0.3pt + grey)
  },
  footer: context {
    set text(size: 7pt, fill: grey)
    line(length: 100%, stroke: 0.4pt + grey)
    let konten = data.banken.filter(b => b.iban != "")
    let n = calc.min(konten.len(), 2)
    // Anschrift und Kontakt in einer Spalte, die Konten in eigenen (eine IBAN
    // passt in 7 pt sicher in eine Zeile)
    grid(
      columns: (1fr,) + (auto,) * n,
      column-gutter: 8mm,
      lines(
        s.name + if s.zusatz != "" { ", " + s.zusatz },
        s.strasse + " · " + s.plz + " " + s.ort,
        (if s.telefon != "" { "Tel. " + s.telefon }, s.email, s.web).filter(x => x != none and x != "").join(" · "),
        (
          if s.steuernummer != "" { "Steuernummer " + s.steuernummer },
          if s.ustidnr != "" { "USt-IdNr. " + s.ustidnr },
        ).filter(x => x != none).join(" · "),
      ),
      ..konten.slice(0, n).map(b => lines(
        b.name,
        if b.inhaber != "" { "Inhaber " + b.inhaber },
        "IBAN " + b.iban.replace(" ", "\u{a0}"),
        if b.bic != "" { "BIC " + b.bic },
      )),
    )
    // mehr als zwei Konten: die übrigen in einer Zeile darunter
    for b in konten.slice(calc.min(konten.len(), 2)) [
      #b.name · IBAN #b.iban #if b.bic != "" [· BIC #b.bic] \
    ]
    align(right, [Seite #counter(page).display("1 von 1", both: true)])
  },
)

// Seite 1: Inhalt erst unter dem Anschriftfeld
#v(inhalt-y - rand-oben)

#text(size: 14pt, weight: "bold", data.art + " " + data.nummer)
#if data.projekt != none [
  #v(-0.3em)
  Projekt: #data.projekt
]
#if data.at("ansprechpartner", default: none) != none [
  #v(-0.3em)
  Ihr Ansprechpartner: #data.ansprechpartner
]
#v(0.5em)
#if data.einleitung != "" [
  #data.einleitung
  #v(0.3em)
]

// Positionen. Die letzte Position bildet mit Summe, Hinweisen und
// Zahlungsbedingung einen Block, der nicht umbricht: passt er nicht mehr auf
// die Seite, wandert er geschlossen auf die nächste, die Summe steht nie allein.
// Mit Umsatzsteuer kommt die Spalte „USt %“ je Position dazu (nicht als Kleinunternehmer).
#let mit-ust = not data.kleinunternehmer
#let spalten = if mit-ust { (8mm, 1fr, 14mm, 15mm, 20mm, 12mm, 20mm) } else { (8mm, 1fr, 15mm, 16mm, 22mm, 22mm) }
#let letzte = spalten.len() - 1
// Abweichungen vom Angebot sind mit ◆ und einem Hinweis unter der Position gekennzeichnet
#let markiert = rgb("#9a3412")
#let zeile(p) = (
  if p.at("abweichung", default: none) != none [#text(fill: markiert)[◆] #str(p.nr)] else [#str(p.nr)],
  {
    p.bezeichnung
    if p.beschreibung != "" [ \ #text(size: 8pt, fill: grey, p.beschreibung)]
    if p.at("liefertermin", default: none) != none [ \ #text(size: 8pt, fill: grey)[Liefertermin #p.liefertermin]]
    if p.at("abweichung", default: none) != none [ \ #text(size: 8pt, fill: markiert)[Abweichend vom Angebot: #p.abweichung]]
  },
  p.menge,
  p.einheit_text,
  p.einzelpreis,
  ..if mit-ust { (p.satz,) },
  p.gesamt,
)
#let tabelle(zeilen, kopf: true) = table(
  columns: spalten,
  stroke: none,
  // rechts ohne Abstand: „Gesamt“ steht bündig mit dem Gesamtbetrag
  inset: (x, _) => (left: 4pt, right: if x == letzte { 0pt } else { 4pt }, y: 5pt),
  align: (right, left, right, left, right) + if mit-ust { (right, right) } else { (right,) },
  ..if kopf {
    (
      table.header(repeat: true, [*Nr.*], [*Bezeichnung*], [*Menge*], [*Einheit*], [*Einzelpreis*], ..if mit-ust { ([*USt %*],) }, [*Gesamt*]),
      table.hline(stroke: 0.6pt),
    )
  },
  ..zeilen.map(zeile).flatten(),
)
#let pos = data.positionen
#let n-vorne = calc.max(pos.len() - 1, 0)

#if n-vorne > 0 {
  // Marke im Block: frei stehend wanderte sie mit dem nächsten Block auf die neue Seite
  block(below: 0pt, {
    tabelle(pos.slice(0, n-vorne))
    [#metadata(none) <tabelle-ende>]
  })
}
#block(breakable: false, above: 0pt, {
  set block(spacing: 0.3em)
  // auf einer neuen Seite bekommt der Block den Tabellenkopf
  context {
    let kopf = n-vorne == 0 or here().page() > locate(<tabelle-ende>).page()
    tabelle(pos.slice(n-vorne), kopf: kopf)
  }
  line(length: 100%, stroke: 0.6pt)
  v(0.4em)
  align(right, grid(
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
  // Hinweise (Kleinunternehmer), Abweichungen, Liefertermin, Anzahlung und Schlusstext
  v(0.8cm)
  for h in data.hinweise [
    #h \
  ]
  if data.at("abweichungen", default: false) {
    v(0.3cm)
    [#text(fill: markiert)[◆] Diese Positionen weichen von unserem Angebot #data.at("angebot", default: "") ab.]
  }
  let entfallen = data.at("entfallen", default: ())
  if entfallen.len() > 0 {
    v(0.3cm)
    [Gegenüber dem Angebot entfallen: #entfallen.join(", ").]
  }
  if data.at("liefertermin", default: none) != none {
    v(0.3cm)
    [Voraussichtlicher Liefertermin: #data.liefertermin.]
  }
  if data.at("anzahlung", default: none) != none {
    v(0.3cm)
    data.anzahlung
  }
  if data.schluss != "" {
    v(0.3cm)
    data.schluss
  }
})
