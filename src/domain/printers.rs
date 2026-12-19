// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Brother label printers (QL and PT series): finding them, asking for their
//! status, and the connections to talk to them (USB, serial, network).
//!
//! Both series answer the same status request (`ESC i S`) with a 32-byte reply
//! that names the series, the model, the loaded medium (width, length, kind,
//! colours) and errors. That is how ElagER learns the model and the medium
//! "from the interface". Media and printers set up by the user live in the
//! tables `elager_medium` and `elager_drucker` (edited through the generic
//! endpoints, see `misc::GENERIC_TABLES`).
//!
//! Connections, written as (`anschluss`, `adresse`):
//! * `usb`: `/dev/usb/lp0` (Linux printer driver, works next to CUPS), or the
//!   USB serial number / `04f9:209d` (direct USB access, detaches the driver)
//! * `seriell`: `/dev/ttyUSB0`, `COM3`, optionally with baud rate `@9600`
//! * `netz`: `host` or `host:port` (raw port 9100). The status comes by SNMP
//!   (Brother OID `1.3.6.1.4.1.2435.3.3.9.1.6.1.0` holds the same 32 bytes);
//!   older models (QL-7xx) do not answer the status request on port 9100.
//! * `cups`: the name of a CUPS queue: an office printer, labels on sheets of
//!   paper (see `super::sheet`)

pub mod raster;

use super::invalid;
use crate::db::{Db, Row, RowExt, Value};
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

pub const BROTHER_VID: u16 = 0x04f9;
const STATUS_LEN: usize = 32;
const TIMEOUT: Duration = Duration::from_secs(3);
/// How long a printer busy with an earlier job may refuse a new one
const BUSY_WAIT: Duration = Duration::from_secs(120);

// ---------------------------------------------------------------------------
// Status reply
// ---------------------------------------------------------------------------

/// The parsed 32-byte status reply.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Status {
    /// "QL" or "PT"
    pub serie: String,
    /// Model name if the code is known, else e.g. "PT (Code 0x69)"
    pub modell: String,
    pub modell_code: u8,
    /// Readable errors (empty = ready)
    pub fehler: Vec<String>,
    pub medium: MediumInfo,
    /// What the printer is doing: "bereit", "druckt", …
    pub phase: String,
    /// The raw reply as hex, for diagnosis
    pub roh: String,
}

/// The loaded medium as the printer reports it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MediumInfo {
    /// Width in mm (0 = nothing loaded)
    pub breite: u8,
    /// Length in mm (0 = endless)
    pub laenge: u8,
    /// Kind as stored in `elager_medium.Art`: endlos, gestanzt, tze, …
    pub art: String,
    pub art_code: u8,
    /// Tape colour (PT only), e.g. "weiß"
    pub bandfarbe: Option<String>,
    /// Print colour (PT only), e.g. "schwarz"
    pub textfarbe: Option<String>,
}

/// QL model codes from Brother's raster command reference (status byte 4).
/// PT models with the 128-pin, 180-dpi head that ElagER's PT raster is made for
/// (status model codes from Brother's raster references and ptouch-print). The
/// 360-dpi models (PT-P900/P950NW, P910BT …) get no print jobs.
const PT_MODELS: &[(u8, &str)] = &[
    (0x64, "PT-H500"),
    (0x65, "PT-E550W"),
    (0x66, "PT-E500"),
    (0x67, "PT-P700"),
    (0x68, "PT-P750W"),
    (0x76, "PT-P710BT"),
];

const QL_MODELS: &[(u8, &str)] = &[
    (0x31, "QL-560"),
    (0x32, "QL-570"),
    (0x33, "QL-580N"),
    (0x35, "QL-700"),
    (0x36, "QL-710W"),
    (0x37, "QL-720NW"),
    (0x38, "QL-800"),
    (0x39, "QL-810W"),
    (0x41, "QL-820NWB"),
    (0x43, "QL-1100"),
    (0x44, "QL-1110NWB"),
    (0x45, "QL-1115NWB"),
    (0x47, "QL-600"),
    (0x51, "QL-650TD"),
];

/// Kind of medium (status byte 11).
fn media_kind(code: u8) -> &'static str {
    match code {
        0x00 => "",
        0x0a | 0x4a => "endlos",
        0x0b | 0x4b => "gestanzt",
        0x01 => "tze",
        0x03 => "tze-unlaminiert",
        0x04 => "textil",
        0x11 => "schrumpfschlauch",
        0x13 => "fle",
        0x14 => "flex-id",
        0x15 => "satin",
        0x17 => "schrumpfschlauch-3:1",
        0xff => "unbekannt",
        _ => "anderes",
    }
}

/// Tape colour (status byte 24, PT).
fn tape_colour(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 => return None,
        0x01 => "weiß",
        0x02 => "andere",
        0x03 => "transparent",
        0x04 => "rot",
        0x05 => "blau",
        0x06 => "gelb",
        0x07 => "grün",
        0x08 => "schwarz",
        0x09 => "transparent (weiße Schrift)",
        0x20 => "matt weiß",
        0x21 => "matt transparent",
        0x22 => "matt silber",
        0x23 => "satin gold",
        0x24 => "satin silber",
        0x30 => "blau (D)",
        0x31 => "rot (D)",
        0x40 => "fluoreszierend orange",
        0x41 => "fluoreszierend gelb",
        0x50 => "beerenpink",
        0x51 => "hellgrau",
        0x52 => "limettengrün",
        0x60 => "gelb (F)",
        0x61 => "pink (F)",
        0x62 => "blau (F)",
        0x70 => "weiß (Schrumpfschlauch)",
        0x90 => "weiß (Flexi)",
        0x91 => "gelb (Flexi)",
        0xf0 => "Reinigungsband",
        0xf1 => "Schablone",
        0xff => "nicht kompatibel",
        _ => "unbekannt",
    })
}

/// Print colour (status byte 25, PT).
fn text_colour(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 => return None,
        0x01 => "weiß",
        0x02 => "andere",
        0x04 => "rot",
        0x05 => "blau",
        0x08 => "schwarz",
        0x0a => "gold",
        0x62 => "blau (F)",
        0xf0 => "Reinigung",
        0xf1 => "Schablone",
        0xff => "nicht kompatibel",
        _ => "unbekannt",
    })
}

const ERRORS_1: &[(u8, &str)] = &[
    (0x01, "Kein Medium eingelegt"),
    (0x02, "Medium zu Ende"),
    (0x04, "Schneidmesser blockiert"),
    (0x08, "Akku schwach"),
    (0x10, "Drucker wird gerade benutzt"),
    (0x20, "Drucker ausgeschaltet"),
    (0x40, "Falsches Netzteil"),
    (0x80, "Lüfter defekt"),
];
const ERRORS_2: &[(u8, &str)] = &[
    (0x01, "Falsches Medium – bitte wechseln"),
    (0x02, "Erweiterungspuffer voll"),
    (0x04, "Übertragungsfehler"),
    (0x08, "Puffer voll"),
    (0x10, "Deckel offen"),
    (0x20, "Überhitzt oder abgebrochen"),
    (0x40, "Medium wird nicht eingezogen"),
    (0x80, "Systemfehler"),
];

/// Parses a status reply. Refuses anything that is not a Brother status.
pub fn parse_status(b: &[u8]) -> Result<Status> {
    if b.len() < STATUS_LEN {
        bail!("Statusantwort zu kurz ({} statt {STATUS_LEN} Bytes)", b.len());
    }
    if b[0] != 0x80 || b[1] != 0x20 || b[2] != 0x42 {
        bail!("Keine Brother-Statusantwort (Kennung {:02x} {:02x} {:02x})", b[0], b[1], b[2]);
    }
    let serie = match b[3] {
        0x34 => "QL",
        0x30 => "PT",
        s => bail!("Unbekannte Druckerserie (Code {s:#04x})"),
    };
    let code = b[4];
    let modell = match serie {
        "QL" => QL_MODELS.iter().find(|(c, _)| *c == code).map(|(_, m)| m.to_string()),
        _ => PT_MODELS.iter().find(|(c, _)| *c == code).map(|(_, m)| m.to_string()),
    }
    .unwrap_or_else(|| format!("{serie} (Code {code:#04x})"));
    let mut fehler = Vec::new();
    for (bit, text) in ERRORS_1 {
        if b[8] & bit != 0 {
            fehler.push(text.to_string());
        }
    }
    for (bit, text) in ERRORS_2 {
        if b[9] & bit != 0 {
            fehler.push(text.to_string());
        }
    }
    let phase = match (b[18], b[19]) {
        (0x04, _) => "ausgeschaltet",
        (0x02, _) => "Fehler",
        (_, 0x01) => "druckt",
        _ => "bereit",
    };
    let pt = serie == "PT";
    Ok(Status {
        serie: serie.into(),
        modell,
        modell_code: code,
        fehler,
        medium: MediumInfo {
            breite: b[10],
            laenge: b[17],
            art: media_kind(b[11]).into(),
            art_code: b[11],
            bandfarbe: if pt { tape_colour(b[24]).map(Into::into) } else { None },
            textfarbe: if pt { text_colour(b[25]).map(Into::into) } else { None },
        },
        phase: phase.into(),
        roh: b[..STATUS_LEN].iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" "),
    })
}

/// Invalidate (clears a half-sent job), initialize, request status. QL wants
/// 200 null bytes, PT 100; 200 suits both.
pub fn status_request() -> Vec<u8> {
    let mut v = vec![0u8; 200];
    v.extend_from_slice(&[0x1b, 0x40, 0x1b, 0x69, 0x53]);
    v
}

/// Series from a model name ("QL-820NWB", "Brother PT-P750W").
pub fn series_of(model: &str) -> Option<&'static str> {
    let m = model.to_uppercase();
    if m.contains("QL-") || m.contains("QL ") {
        Some("QL")
    } else if m.contains("PT-") || m.contains("PT ") || m.contains("P-TOUCH") {
        Some("PT")
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Connections
// ---------------------------------------------------------------------------

/// An open connection to a printer.
pub enum Conn {
    /// Linux printer driver (`/dev/usb/lp0`), opened non-blocking
    File(std::fs::File),
    Usb { w: nusb::io::EndpointWrite<nusb::transfer::Bulk>, r: nusb::io::EndpointRead<nusb::transfer::Bulk> },
    Serial(Box<dyn serialport::SerialPort>),
    Tcp(std::net::TcpStream),
}

impl Conn {
    /// Opens the connection described by (`anschluss`, `adresse`).
    pub fn open(anschluss: &str, adresse: &str) -> Result<Conn> {
        Self::open_for(anschluss, adresse, Duration::ZERO)
    }

    /// Opens the connection for a job: a network printer that refuses while it
    /// prints an earlier job is waited for up to `BUSY_WAIT` (a status request
    /// does not wait: there a refusal means nothing listens).
    pub fn open_waiting(anschluss: &str, adresse: &str) -> Result<Conn> {
        Self::open_for(anschluss, adresse, BUSY_WAIT)
    }

    fn open_for(anschluss: &str, adresse: &str, busy_wait: Duration) -> Result<Conn> {
        let adresse = adresse.trim();
        if adresse.is_empty() {
            bail!("Adresse des Druckers fehlt");
        }
        match anschluss {
            "usb" if adresse.starts_with('/') => open_file(adresse),
            "usb" if adresse.contains(['/', '\\']) => bail!("{adresse} ist keine USB-Druckeradresse (/dev/usb/lpN, Seriennummer oder 04f9:pid)"),
            "usb" => open_usb(adresse),
            "seriell" => {
                let (port, baud) = match adresse.rsplit_once('@') {
                    Some((p, b)) => (p, b.parse::<u32>().map_err(|_| anyhow!("Baudrate „{b}“ ist keine Zahl"))?),
                    None => (adresse, 9600),
                };
                // only ports the system lists as serial ports: never an arbitrary file
                let known = serialport::available_ports().unwrap_or_default();
                if !known.iter().any(|k| k.port_name == port) {
                    bail!("{port} ist keine serielle Schnittstelle dieses Rechners");
                }
                let p = serialport::new(port, baud)
                    .timeout(TIMEOUT)
                    .flow_control(serialport::FlowControl::Hardware)
                    .open()
                    .with_context(|| format!("Serielle Schnittstelle {port} lässt sich nicht öffnen"))?;
                Ok(Conn::Serial(p))
            }
            "netz" => {
                use std::net::ToSocketAddrs;
                let target = if let Ok(ip) = adresse.parse::<std::net::IpAddr>() {
                    std::net::SocketAddr::new(ip, 9100).to_string()
                } else if adresse.contains(':') && !adresse.starts_with('[') && adresse.matches(':').count() == 1 {
                    adresse.to_string()
                } else if adresse.starts_with('[') && adresse.contains("]:") {
                    adresse.to_string()
                } else {
                    format!("{adresse}:9100")
                };
                let addr = target
                    .to_socket_addrs()
                    .with_context(|| format!("Adresse {target} ist ungültig"))?
                    .next()
                    .ok_or_else(|| anyhow!("Adresse {target} ist nicht auflösbar"))?;
                // a QL busy printing refuses new connections: wait for it
                let deadline = Instant::now() + busy_wait;
                let s = loop {
                    match std::net::TcpStream::connect_timeout(&addr, TIMEOUT) {
                        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(500)),
                        r => break r.with_context(|| format!("Drucker unter {target} ist nicht erreichbar"))?,
                    }
                };
                s.set_read_timeout(Some(TIMEOUT))?;
                s.set_write_timeout(Some(Duration::from_secs(30)))?;
                Ok(Conn::Tcp(s))
            }
            other => bail!("Unbekannter Anschluss „{other}“ (usb, seriell oder netz)"),
        }
    }

    /// Sends a job. A long job (many labels, each cut) takes as long as the
    /// printer needs: the limit is 30 s without progress, not for the whole job.
    pub fn send(&mut self, data: &[u8]) -> Result<()> {
        const STALL: Duration = Duration::from_secs(30);
        match self {
            Conn::File(f) => {
                // non-blocking: retry while the driver's buffer is full
                let mut deadline = Instant::now() + STALL;
                let mut rest = data;
                while !rest.is_empty() {
                    match f.write(rest) {
                        Ok(n) => {
                            rest = &rest[n..];
                            deadline = Instant::now() + STALL;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(20))
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            bail!("Der Drucker nimmt seit {} s nichts mehr an", STALL.as_secs())
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                Ok(())
            }
            Conn::Usb { w, .. } => {
                w.write_all(data)?;
                w.flush()?;
                Ok(())
            }
            Conn::Serial(p) => {
                // each write may wait for the printer (hardware flow control) up to STALL
                p.set_timeout(STALL)?;
                Ok(p.write_all(data)?)
            }
            Conn::Tcp(s) => Ok(s.write_all(data)?),
        }
    }

    /// Reads `n` bytes, polling until `timeout`.
    pub fn receive(&mut self, n: usize, timeout: Duration) -> Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut out = Vec::with_capacity(n);
        let mut buf = vec![0u8; n.max(64)];
        while out.len() < n {
            let want = n - out.len();
            let got = match self {
                Conn::File(f) => f.read(&mut buf[..want]),
                Conn::Usb { r, .. } => r.read(&mut buf[..want]),
                Conn::Serial(p) => p.read(&mut buf[..want]),
                Conn::Tcp(s) => s.read(&mut buf[..want]),
            };
            match got {
                Ok(0) => {}
                Ok(k) => out.extend_from_slice(&buf[..k]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => return Err(e.into()),
            }
            if out.len() < n {
                if Instant::now() >= deadline {
                    bail!("Der Drucker hat nicht geantwortet ({} von {n} Bytes)", out.len());
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        Ok(out)
    }

    /// Asks for the status and parses the reply.
    pub fn status(&mut self) -> Result<Status> {
        self.send(&status_request())?;
        parse_status(&self.receive(STATUS_LEN, TIMEOUT)?)
    }
}

/// `/dev/usb/lp<N>`: the only device files a USB printer is reached by.
fn is_lp_path(path: &str) -> bool {
    path.strip_prefix("/dev/usb/lp").is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(target_os = "linux")]
fn open_file(path: &str) -> Result<Conn> {
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    const O_NONBLOCK: i32 = 0o4000;
    // never open (and write the status request into) anything but a printer device
    if !is_lp_path(path) || !std::fs::metadata(path).is_ok_and(|m| m.file_type().is_char_device()) {
        bail!("{path} ist kein USB-Drucker (/dev/usb/lpN)");
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
        .with_context(|| format!("{path} lässt sich nicht öffnen (Benutzer in der Gruppe „lp“?)"))?;
    Ok(Conn::File(f))
}

#[cfg(not(target_os = "linux"))]
fn open_file(path: &str) -> Result<Conn> {
    bail!("Gerätedatei {path} gibt es nur unter Linux")
}

/// Finds a Brother USB device by serial number or "vid:pid".
fn usb_device(adresse: &str) -> Result<nusb::DeviceInfo> {
    use nusb::MaybeFuture;
    let wanted_pid = adresse
        .split_once(':')
        .and_then(|(v, p)| (u16::from_str_radix(v, 16).ok() == Some(BROTHER_VID)).then_some(p))
        .and_then(|p| u16::from_str_radix(p, 16).ok());
    nusb::list_devices()
        .wait()
        .context("USB-Geräte lassen sich nicht auflisten")?
        .filter(|d| d.vendor_id() == BROTHER_VID)
        .find(|d| match wanted_pid {
            Some(pid) => d.product_id() == pid,
            None => d.serial_number() == Some(adresse),
        })
        .ok_or_else(|| anyhow!("Brother-USB-Gerät „{adresse}“ ist nicht angeschlossen"))
}

fn open_usb(adresse: &str) -> Result<Conn> {
    use nusb::descriptors::TransferType;
    use nusb::transfer::{Bulk, Direction, In, Out};
    use nusb::MaybeFuture;
    let info = usb_device(adresse)?;
    let dev = info
        .open()
        .wait()
        .with_context(|| format!("USB-Gerät „{adresse}“ lässt sich nicht öffnen (Rechte auf /dev/bus/usb?)"))?;
    // the printer interface (class 7) with one bulk endpoint each way
    let cfg = dev.active_configuration().map_err(|e| anyhow!("USB-Konfiguration: {e}"))?;
    let (num, out_ep, in_ep) = cfg
        .interfaces()
        .filter_map(|i| i.alt_settings().next())
        .filter(|a| a.class() == 7)
        .find_map(|a| {
            let bulk = |dir| a.endpoints().find(|e| e.transfer_type() == TransferType::Bulk && e.direction() == dir).map(|e| e.address());
            Some((a.interface_number(), bulk(Direction::Out)?, bulk(Direction::In)?))
        })
        .ok_or_else(|| anyhow!("Das USB-Gerät hat keine Drucker-Schnittstelle"))?;
    drop(cfg);
    let intf = dev.detach_and_claim_interface(num).wait().context("Drucker-Schnittstelle ist belegt")?;
    // The timeout holds for each transfer: small transfers make it "30 s without
    // progress" as in Conn::send – a 16 KB one is several PT labels, which a
    // printer half-cutting a strip may take longer than 30 s to take in.
    let w = intf.endpoint::<Bulk, Out>(out_ep)?.writer(1024).with_write_timeout(Duration::from_secs(30));
    let r = intf.endpoint::<Bulk, In>(in_ep)?.reader(64).with_read_timeout(Duration::from_millis(200));
    Ok(Conn::Usb { w, r })
}

/// Opens, asks for the status, closes. Blocking. Network printers are asked
/// by SNMP first; the raw port (status request as data) only if `raw` – a
/// printer that is no Brother might print it as text.
pub fn query_status(anschluss: &str, adresse: &str, raw: bool) -> Result<Status> {
    if anschluss == "netz" {
        let host = host_of(adresse);
        match snmp_get(&host, BROTHER_STATUS_OID) {
            Ok(b) => return parse_status(&b),
            Err(snmp) if raw => {
                return Conn::open(anschluss, adresse)
                    .and_then(|mut c| c.status())
                    .map_err(|e| anyhow!("{e:#} (SNMP: {snmp:#})"));
            }
            Err(snmp) => bail!("{snmp:#} – den Rohport fragt ElagER nur bei eingetragenen Druckern oder mit Port in der Adresse (host:9100)"),
        }
    }
    Conn::open(anschluss, adresse)?.status()
}

/// "host:port" or "[v6]:port" (not a bare IPv6 address).
fn has_port(adresse: &str) -> bool {
    let a = adresse.trim();
    a.contains("]:") || (!a.starts_with('[') && a.matches(':').count() == 1)
}

/// Host part of "host", "host:port", "[v6]:port".
fn host_of(adresse: &str) -> String {
    let a = adresse.trim();
    if let Some(rest) = a.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest).to_string();
    }
    match a.matches(':').count() {
        1 => a.split(':').next().unwrap_or(a).to_string(),
        _ => a.to_string(),
    }
}

// ---------------------------------------------------------------------------
// SNMP v1 GET (just enough for one OCTET STRING, community "public")
// ---------------------------------------------------------------------------

const BROTHER_STATUS_OID: &str = "1.3.6.1.4.1.2435.3.3.9.1.6.1.0";

fn ber(tag: u8, v: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = v.len();
    if n < 128 {
        out.push(n as u8);
    } else {
        let b: Vec<u8> = n.to_be_bytes().into_iter().skip_while(|x| *x == 0).collect();
        out.push(0x80 | b.len() as u8);
        out.extend(b);
    }
    out.extend_from_slice(v);
    out
}

fn ber_oid(oid: &str) -> Result<Vec<u8>> {
    let p: Vec<u64> = oid.split('.').map(str::parse).collect::<Result<_, _>>().map_err(|_| anyhow!("OID {oid} ungültig"))?;
    if p.len() < 2 {
        bail!("OID {oid} zu kurz");
    }
    let mut out = vec![(40 * p[0] + p[1]) as u8];
    for &x in &p[2..] {
        let mut s = vec![(x & 0x7f) as u8];
        let mut y = x >> 7;
        while y > 0 {
            s.push(0x80 | (y & 0x7f) as u8);
            y >>= 7;
        }
        out.extend(s.into_iter().rev());
    }
    Ok(ber(0x06, &out))
}

/// Reads one TLV at `i`: (tag, value, next index).
fn ber_read(b: &[u8], i: usize) -> Result<(u8, &[u8], usize)> {
    let short = || anyhow!("SNMP-Antwort unvollständig");
    let tag = *b.get(i).ok_or_else(short)?;
    let l0 = *b.get(i + 1).ok_or_else(short)? as usize;
    let (len, start) = if l0 & 0x80 == 0 {
        (l0, i + 2)
    } else {
        let n = l0 & 0x7f;
        if n == 0 || n > 4 {
            bail!("SNMP-Antwort mit ungültiger Länge");
        }
        let bytes = b.get(i + 2..i + 2 + n).ok_or_else(short)?;
        (bytes.iter().fold(0usize, |a, x| (a << 8) | *x as usize), i + 2 + n)
    };
    let end = start.checked_add(len).ok_or_else(short)?;
    let v = b.get(start..end).ok_or_else(short)?;
    Ok((tag, v, end))
}

fn snmp_request(oid: &str, id: u8) -> Result<Vec<u8>> {
    let int = |x: u8| ber(0x02, &[x]);
    let varbind = ber(0x30, &ber(0x30, &[ber_oid(oid)?, vec![0x05, 0x00]].concat()));
    let pdu = ber(0xa0, &[int(id), int(0), int(0), varbind].concat());
    Ok(ber(0x30, &[int(0), ber(0x04, b"public"), pdu].concat()))
}

/// The OCTET STRING value of `oid` in an SNMP response to request `id`.
fn snmp_value(d: &[u8], id: u8) -> Result<Vec<u8>> {
    let (_, msg, _) = ber_read(d, 0)?;
    let (_, _, i) = ber_read(msg, 0)?; // version
    let (_, _, i) = ber_read(msg, i)?; // community
    let (tag, pdu, _) = ber_read(msg, i)?;
    if tag != 0xa2 {
        bail!("keine SNMP-Antwort (PDU {tag:#04x})");
    }
    let (_, rid, j) = ber_read(pdu, 0)?;
    if rid != [id] {
        bail!("SNMP-Antwort gehört zu einer anderen Anfrage");
    }
    let (_, err, j) = ber_read(pdu, j)?;
    if err.iter().any(|x| *x != 0) {
        bail!("SNMP-Fehler {}", err.last().copied().unwrap_or(0));
    }
    let (_, _, j) = ber_read(pdu, j)?; // error index
    let (_, list, _) = ber_read(pdu, j)?;
    let (_, vb, _) = ber_read(list, 0)?;
    let (_, _, k) = ber_read(vb, 0)?; // oid
    let (tag, val, _) = ber_read(vb, k)?;
    if tag != 0x04 {
        bail!("SNMP-Wert ist kein Bytefeld (Typ {tag:#04x})");
    }
    Ok(val.to_vec())
}

/// SNMP v1 GET of one OCTET STRING (UDP 161, community "public").
fn snmp_get(host: &str, oid: &str) -> Result<Vec<u8>> {
    use std::net::{ToSocketAddrs, UdpSocket};
    let addr = (host, 161).to_socket_addrs()?.next().ok_or_else(|| anyhow!("{host} ist nicht auflösbar"))?;
    let sock = UdpSocket::bind(if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
    // connected: only datagrams from the printer are received
    sock.connect(addr)?;
    sock.set_read_timeout(Some(Duration::from_millis(1500)))?;
    // request id from a fresh UUID, 1..=127 (one byte, positive INTEGER)
    let id = uuid::Uuid::new_v4().as_bytes()[0] % 127 + 1;
    let req = snmp_request(oid, id)?;
    let mut buf = [0u8; 1500];
    for _ in 0..2 {
        sock.send(&req)?;
        if let Ok(n) = sock.recv(&mut buf) {
            return snmp_value(&buf[..n], id);
        }
    }
    bail!("keine SNMP-Antwort von {host}")
}

// ---------------------------------------------------------------------------
// Finding printers
// ---------------------------------------------------------------------------

/// A printer (or candidate port) found on one of the interfaces.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub anschluss: String,
    pub adresse: String,
    /// Model as the interface names it (USB product, mDNS), if any
    pub modell: Option<String>,
    pub serie: Option<String>,
    /// Where it was found: "USB", "USB (Druckertreiber)", "seriell", "Netz (mDNS)", "CUPS"
    pub quelle: String,
    /// Already set up in elager_drucker (its ID)
    pub drucker_id: Option<i64>,
}

/// USB: Brother devices; those bound to the Linux printer driver are offered
/// as `/dev/usb/lpN` (works next to CUPS).
fn find_usb() -> Vec<Found> {
    use nusb::MaybeFuture;
    let Ok(list) = nusb::list_devices().wait() else { return vec![] };
    let lp = usb_printer_nodes();
    list.filter(|d| d.vendor_id() == BROTHER_VID)
        .map(|d| {
            let modell = d.product_string().map(|s| s.trim().to_string());
            let node = lp.iter().find(|(bus, addr, _)| *bus == d.bus_id() && *addr == d.device_address()).map(|(_, _, n)| n.clone());
            let (adresse, quelle) = match node {
                Some(n) => (n, "USB (Druckertreiber)"),
                None => (
                    d.serial_number().map(str::to_string).unwrap_or_else(|| format!("{BROTHER_VID:04x}:{:04x}", d.product_id())),
                    "USB",
                ),
            };
            Found {
                anschluss: "usb".into(),
                adresse,
                serie: modell.as_deref().and_then(series_of).map(Into::into),
                modell,
                quelle: quelle.into(),
                drucker_id: None,
            }
        })
        .collect()
}

/// (bus, device address, /dev/usb/lpN) of devices bound to the Linux printer driver.
#[cfg(target_os = "linux")]
fn usb_printer_nodes() -> Vec<(String, u8, String)> {
    let Ok(dir) = std::fs::read_dir("/sys/class/usbmisc") else { return vec![] };
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok().map(|s| s.trim().to_string());
    dir.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("lp") {
                return None;
            }
            // …/usbmisc/lp0/device = the interface; its parent is the device
            let dev = std::fs::canonicalize(e.path().join("device")).ok()?.parent()?.to_path_buf();
            let bus = read(dev.join("busnum"))?;
            let addr = read(dev.join("devnum"))?.parse().ok()?;
            Some((bus, addr, format!("/dev/usb/{name}")))
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn usb_printer_nodes() -> Vec<(String, u8, String)> {
    vec![]
}

/// Serial ports: candidates only (the model shows after a status request).
fn find_serial() -> Vec<Found> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let modell = match &p.port_type {
                serialport::SerialPortType::UsbPort(u) => u.product.clone(),
                _ => None,
            };
            Found {
                anschluss: "seriell".into(),
                adresse: p.port_name,
                serie: modell.as_deref().and_then(series_of).map(Into::into),
                modell,
                quelle: "seriell".into(),
                drucker_id: None,
            }
        })
        .collect()
}

/// Network: Brother printers announce their raw port by mDNS
/// (`_pdl-datastream._tcp`) with the model in the TXT record `ty`/`product`.
fn find_network(wait: Duration) -> Vec<Found> {
    use mdns_sd::{ServiceDaemon, ServiceEvent};
    let Ok(mdns) = ServiceDaemon::new() else { return vec![] };
    let Ok(rx) = mdns.browse("_pdl-datastream._tcp.local.") else { return vec![] };
    let deadline = Instant::now() + wait;
    let mut out: Vec<Found> = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(ev) = rx.recv_timeout(left) else { break };
        let ServiceEvent::ServiceResolved(info) = ev else { continue };
        let txt = |k: &str| info.get_property_val_str(k).map(|s| s.trim_matches(|c| c == '(' || c == ')').to_string());
        let modell = txt("ty").or_else(|| txt("product"));
        let Some(m) = modell.filter(|m| m.to_lowercase().contains("brother") || series_of(m).is_some()) else { continue };
        let Some(ip) = info.get_addresses_v4().into_iter().next() else { continue };
        let adresse = if info.get_port() == 9100 { ip.to_string() } else { format!("{ip}:{}", info.get_port()) };
        if out.iter().any(|f| f.adresse == adresse) {
            continue;
        }
        let modell = m.trim_start_matches("Brother").trim().to_string();
        out.push(Found {
            anschluss: "netz".into(),
            adresse,
            serie: series_of(&modell).map(Into::into),
            modell: Some(modell),
            quelle: "Netz (mDNS)".into(),
            drucker_id: None,
        });
    }
    let _ = mdns.shutdown();
    out
}

/// CUPS: the queues of office printers (labels on sheets of paper).
fn find_cups() -> Vec<Found> {
    super::sheet::queues()
        .into_iter()
        .map(|q| Found { anschluss: super::sheet::CUPS.into(), adresse: q, modell: None, serie: Some(super::render::SHEET.into()), quelle: "CUPS".into(), drucker_id: None })
        .collect()
}

/// Searches all interfaces (blocking, about `wait` long for the network) and
/// marks what is already set up.
pub async fn discover(db: &Db, wait: Duration) -> Result<Vec<Found>> {
    let mut found = tokio::task::spawn_blocking(move || {
        let net = std::thread::spawn(move || find_network(wait));
        let mut v = find_usb();
        v.extend(find_serial());
        v.extend(find_cups());
        v.extend(net.join().unwrap_or_default());
        v
    })
    .await?;
    let known = printers(db).await.unwrap_or_default();
    for f in &mut found {
        f.drucker_id = known
            .iter()
            .find(|r| text(r, "anschluss").as_deref() == Some(&f.anschluss) && text(r, "adresse").as_deref() == Some(&f.adresse))
            .and_then(|r| r.get("id").and_then(Value::as_i64));
    }
    Ok(found)
}

fn text(r: &Row, k: &str) -> Option<String> {
    r.get(k).and_then(Value::to_text)
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

/// The label tables exist (extension v4 installed).
pub async fn available(db: &Db) -> bool {
    let s = db.schema().await;
    s.has_table("elager_medium") && s.has_table("elager_drucker")
}

async fn need_tables(db: &Db) -> Result<()> {
    if !available(db).await {
        return Err(invalid("Die Tabellen für den Etikettendruck fehlen (ElagER-Erweiterung v4 nicht installiert)"));
    }
    Ok(())
}

/// All label media, by series and width.
pub async fn media(db: &Db) -> Result<Vec<Row>> {
    need_tables(db).await?;
    db.query(
        // in the catalogue's order: QL before PT, then by kind, width and length
        "SELECT ID, Bezeichnung, Serie, Art, Material, Breite, Laenge, Druckfarben, Farbe, Klebend, Abloesbar, \
         Ausschneiden, Umriss, Kraeftig, Variante_GUID, Info FROM elager_medium \
         ORDER BY CASE UPPER(Serie) WHEN 'QL' THEN 0 ELSE 1 END, \
         CASE LOWER(Art) WHEN 'endlos' THEN 0 WHEN 'gestanzt' THEN 1 WHEN 'rund' THEN 2 WHEN 'tze' THEN 3 WHEN 'hse' THEN 4 ELSE 5 END, \
         Art, Breite, Laenge, Bezeichnung",
        &[],
    )
    .await
}

/// All printers set up, with the name of their medium.
pub async fn printers(db: &Db) -> Result<Vec<Row>> {
    need_tables(db).await?;
    // the feed correction from v9 on (a read-only older database lacks the column)
    let feed = if db.schema().await.has_col("elager_drucker", "Vorschub") { "d.Vorschub" } else { "NULL AS vorschub" };
    db.query(
        &format!(
            "SELECT d.ID, d.Bezeichnung, d.Serie, d.Modell, d.Anschluss, d.Adresse, d.Medium_ID, m.Bezeichnung AS medium, \
             d.Verwendung, d.Aktiv, d.Info, {feed} FROM elager_drucker d LEFT JOIN elager_medium m ON m.ID = d.Medium_ID \
             ORDER BY d.Bezeichnung"
        ),
        &[],
    )
    .await
}

/// Whether a medium of the table is what the printer reports: same series,
/// width and length (endless media report length 0), each within 0.6 mm.
pub fn medium_fits(status: &Status, medium: &Row) -> bool {
    let num = |k: &str| medium.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    // PT printers report 3.5 mm tape as 4 mm
    let breite = match (status.serie.as_str(), status.medium.breite) {
        ("PT", 4) if (num("breite") - 3.5).abs() < 0.1 => 3.5,
        (_, b) => b as f64,
    };
    text(medium, "serie").is_some_and(|s| s.trim().eq_ignore_ascii_case(&status.serie))
        && status.medium.breite > 0
        && (num("breite") - breite).abs() < 0.6
        && (num("laenge") - status.medium.laenge as f64).abs() < 0.6
}

/// Media of the table that fit what the printer reports (series, width, length).
pub fn matching_media<'a>(status: &Status, media: &'a [Row]) -> Vec<&'a Row> {
    media.iter().filter(|r| medium_fits(status, r)).collect()
}

/// "54 mm endlos", "17 × 54 mm gestanzt", "12 mm tze" – for messages.
fn size_text(breite: f64, laenge: f64, art: &str) -> String {
    let mm = |x: f64| format!("{x}").replace('.', ",");
    let size = if laenge > 0.0 { format!("{} × {} mm", mm(breite), mm(laenge)) } else { format!("{} mm", mm(breite)) };
    if art.is_empty() { size } else { format!("{size} {art}") }
}

// ---------------------------------------------------------------------------
// Media catalogue (CSV) and its import
// ---------------------------------------------------------------------------

/// Brother's QL/PT media as shipped with ElagER (`printers/medien.csv`).
pub const CATALOGUE: &str = include_str!("printers/medien.csv");

/// Columns of a media CSV (semicolon separated, header line first).
const CSV_COLUMNS: [&str; 14] =
    ["bezeichnung", "serie", "art", "material", "breite", "laenge", "druckfarben", "farbe", "klebend", "abloesbar", "ausschneiden", "umriss", "kraeftig", "info"];

/// Rows of a media CSV as table data. The header names the columns (any order,
/// unknown ones ignored, `bezeichnung` and `serie` required); numbers take dot
/// or comma; flags 0/1, ja/nein, true/false; an empty cell is NULL.
pub fn parse_media_csv(csv: &str) -> Result<Vec<crate::db::crud::Data>> {
    let mut lines = csv.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let Some((_, head)) = lines.next() else { return Err(invalid("Die CSV ist leer")) };
    let cell = |c: &str| c.trim().trim_matches('"').trim().to_string();
    let head: Vec<String> = head.trim_start_matches('\u{feff}').split(';').map(|c| cell(c).to_lowercase()).collect();
    for need in ["bezeichnung", "serie"] {
        if !head.iter().any(|h| h == need) {
            return Err(invalid(format!("Der CSV fehlt die Spalte {need} (Kopfzeile: {})", CSV_COLUMNS.join(";"))));
        }
    }
    let mut out = Vec::new();
    for (n, line) in lines {
        let row = n + 1;
        let cells: Vec<String> = line.split(';').map(cell).collect();
        let mut d = crate::db::crud::Data::new();
        for (h, v) in head.iter().zip(cells.iter()) {
            if !CSV_COLUMNS.contains(&h.as_str()) {
                continue;
            }
            let val = if v.is_empty() {
                Value::Null
            } else {
                match h.as_str() {
                    "breite" | "laenge" => Value::Float(
                        v.replace(',', ".").parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0 && *x < 1000.0)
                            .ok_or_else(|| invalid(format!("Zeile {row}: {h} „{v}“ ist kein Maß in mm")))?,
                    ),
                    "kraeftig" => Value::Int(
                        v.parse::<i64>().ok().filter(|k| (0..=3).contains(k)).ok_or_else(|| invalid(format!("Zeile {row}: kraeftig „{v}“ ist keine Stufe 0–3")))?,
                    ),
                    "klebend" | "abloesbar" | "ausschneiden" | "umriss" => Value::Int(match v.to_lowercase().as_str() {
                        "1" | "ja" | "true" | "x" => 1,
                        "0" | "nein" | "false" => 0,
                        _ => return Err(invalid(format!("Zeile {row}: {h} „{v}“ ist nicht 0 oder 1"))),
                    }),
                    "serie" => match v.to_uppercase().as_str() {
                        s @ ("QL" | "PT" | "A4") => Value::Text(s.into()),
                        _ => return Err(invalid(format!("Zeile {row}: Serie „{v}“ (QL, PT oder A4 für Papier)"))),
                    },
                    _ => {
                        // the column sizes of elager_medium: the dry run must refuse what the import would
                        let max = match h.as_str() { "art" | "druckfarben" => 20, "material" => 30, "bezeichnung" | "farbe" => 50, _ => 255 };
                        if v.chars().count() > max {
                            return Err(invalid(format!("Zeile {row}: {h} ist länger als {max} Zeichen")));
                        }
                        Value::Text(v.clone())
                    }
                }
            };
            d.insert(h.clone(), val);
        }
        if d.get("bezeichnung").and_then(Value::to_text).is_none_or(|b| b.is_empty()) {
            return Err(invalid(format!("Zeile {row}: Bezeichnung fehlt")));
        }
        if d.get("serie").is_none_or(|v| matches!(v, Value::Null)) {
            return Err(invalid(format!("Zeile {row}: Serie fehlt")));
        }
        out.push(d);
    }
    Ok(out)
}

/// Result of [`import_media`].
#[derive(Debug, Serialize)]
pub struct ImportReport {
    /// Newly created (or, in a dry run, to be created)
    pub neu: Vec<String>,
    /// Already in the table by name: left as they are
    pub vorhanden: Vec<String>,
    pub probelauf: bool,
}

/// Imports media from a CSV (`None`: the catalogue shipped with ElagER).
/// Media already in the table (same name, case ignored) stay untouched;
/// `dry_run` only reports what would be created.
pub async fn import_media(db: &Db, actor: &super::Actor, csv: Option<&str>, dry_run: bool) -> Result<ImportReport> {
    need_tables(db).await?;
    let rows = parse_media_csv(csv.unwrap_or(CATALOGUE))?;
    let mut known: std::collections::HashSet<String> =
        media(db).await?.iter().filter_map(|r| text(r, "bezeichnung")).map(|b| b.trim().to_lowercase()).collect();
    let mut rep = ImportReport { neu: vec![], vorhanden: vec![], probelauf: dry_run };
    for d in rows {
        let name = d.get("bezeichnung").and_then(Value::to_text).unwrap_or_default().trim().to_string();
        if !known.insert(name.to_lowercase()) {
            rep.vorhanden.push(name);
            continue;
        }
        if !dry_run {
            super::misc::generic_save(db, actor, "elager_medium", None, d).await.map_err(|e| invalid(format!("{name}: {e:#}")))?;
        }
        rep.neu.push(name);
    }
    Ok(rep)
}

/// Status of a connection plus the matching media of the table.
#[derive(Debug, Serialize)]
pub struct StatusReport {
    #[serde(flatten)]
    pub status: Status,
    /// IDs of matching rows in elager_medium
    pub medien: Vec<i64>,
}

pub async fn status(db: &Db, anschluss: &str, adresse: &str) -> Result<StatusReport> {
    if anschluss.trim().eq_ignore_ascii_case(super::sheet::CUPS) {
        let (_, meldung) = super::sheet::queue_state(adresse).await;
        return Err(invalid(format!("{meldung} – ein Bürodrucker meldet kein eingelegtes Medium")));
    }
    // raw port: for printers set up, or when the port is written out
    // raw port 9100: only for printers set up (a written-out other port only for a
    // free connection, which the callers allow only locally or with a token)
    let registered = printers(db).await.unwrap_or_default().iter().any(|r| {
        text(r, "anschluss").as_deref() == Some(anschluss) && text(r, "adresse").as_deref().map(str::trim) == Some(adresse.trim())
    });
    let port_9100 = !has_port(adresse) || adresse.trim().ends_with(":9100");
    let raw = anschluss == "netz" && if registered { port_9100 } else { has_port(adresse) };
    let (a, b) = (anschluss.to_string(), adresse.to_string());
    let status = tokio::task::spawn_blocking(move || query_status(&a, &b, raw))
        .await?
        .map_err(|e| invalid(format!("{e:#}")))?;
    let all = if available(db).await { media(db).await? } else { vec![] };
    let medien = matching_media(&status, &all).iter().filter_map(|r| r.get("id").and_then(Value::as_i64)).collect();
    Ok(StatusReport { status, medien })
}
// ---------------------------------------------------------------------------
// Labels of a box or project, and the check of the loaded medium
// ---------------------------------------------------------------------------

/// What can carry labels, with its kinds of labels.
pub const LABEL_OWNERS: [(&str, &[&str]); 3] =
    [("kiste", &["inhalt", "kiste", "fach"]), ("projekt", &["projekt", "geraet"]), ("bauteilvariante", &["kanban", "reserve"])];

/// Every kind of label, in the order the settings show them.
pub fn label_kinds() -> impl Iterator<Item = &'static str> {
    LABEL_OWNERS.iter().flat_map(|(_, k)| k.iter().copied())
}

/// The kinds of label a printer is meant for (`Verwendung`, comma separated).
fn usage_of(row: &Row) -> impl Iterator<Item = String> + '_ {
    row.text("verwendung").unwrap_or_default().split([',', ';', ' ']).map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()).collect::<Vec<_>>().into_iter()
}

/// Whether a printer is meant for labels of kind `art`.
pub fn meant_for(row: &Row, art: &str) -> bool {
    usage_of(row).any(|k| k == art)
}

/// `Verwendung` as entered, stored checked: known kinds, comma separated, in
/// the settings' order. A kind may stand at several printers (see [`target`]).
pub(crate) async fn check_usage(_tx: &mut crate::db::Tx, _id: Option<i64>, data: &mut crate::db::crud::Data) -> Result<()> {
    let Some(v) = data.get("verwendung") else { return Ok(()) };
    let mut kinds: Vec<String> = Vec::new();
    for k in v.to_text().unwrap_or_default().split([',', ';', ' ']).map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()) {
        if !label_kinds().any(|l| l == k) {
            return Err(invalid(format!("Verwendung: '{k}' ist keine Etikettenart ({})", label_kinds().collect::<Vec<_>>().join(", "))));
        }
        if !kinds.contains(&k) {
            kinds.push(k);
        }
    }
    // in the settings' order
    kinds.sort_by_key(|k| label_kinds().position(|l| l == k));
    // several printers may print the same kind: which one a label takes when
    // none is asked for decides `target` (saved printer, then medium)
    data.insert("verwendung".into(), if kinds.is_empty() { Value::Null } else { Value::Text(kinds.join(",")) });
    Ok(())
}

/// The fixed choices of a printer or medium as the settings offer them, for
/// the fields given: Serie QL/PT/A4 (a medium needs one), Anschluss
/// usb/seriell/netz/cups, Kraeftig 0–3, Breite/Laenge a size in mm (0 or
/// empty: not set, as older entries have it). Stored in their usual spelling.
/// Druckfarben stays free text: the catalogue has weiß, blau, gold, rot …
pub(crate) fn check_values(table: &str, data: &mut crate::db::crud::Data) -> Result<()> {
    let text = |v: &Value| v.to_text().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if let Some(v) = data.get("serie") {
        let val = match text(v).map(|t| t.to_uppercase()) {
            Some(s) if matches!(s.as_str(), "QL" | "PT" | "A4") => Value::Text(s),
            None if table == "elager_drucker" => Value::Null,
            Some(s) => return Err(invalid(format!("Serie „{s}“: QL, PT oder A4 (Papier)"))),
            None => return Err(invalid("Serie fehlt: QL, PT oder A4 (Papier)")),
        };
        data.insert("serie".into(), val);
    }
    if table == "elager_drucker" {
        if let Some(v) = data.get("anschluss") {
            let val = match text(v).map(|t| t.to_lowercase()) {
                Some(s) if matches!(s.as_str(), "usb" | "seriell" | "netz" | "cups") => Value::Text(s),
                Some(s) => return Err(invalid(format!("Anschluss „{s}“: usb, seriell, netz oder cups"))),
                None => return Err(invalid("Anschluss fehlt: usb, seriell, netz oder cups")),
            };
            data.insert("anschluss".into(), val);
        }
        if data.get("adresse").is_some_and(|v| text(v).is_none()) {
            return Err(invalid("Adresse fehlt"));
        }
        return Ok(());
    }
    if let Some(v) = data.get("kraeftig") {
        if text(v).is_some() && !v.as_f64().is_some_and(|k| k.fract() == 0.0 && (0.0..=3.0).contains(&k)) {
            return Err(invalid("Kräftig: Stufe 0–3 (leer = automatisch)"));
        }
    }
    for col in ["breite", "laenge"] {
        if let Some(v) = data.get(col) {
            if text(v).is_some() && !v.as_f64().is_some_and(|x| x.is_finite() && (0.0..1000.0).contains(&x)) {
                return Err(invalid(format!("{}: ein Maß in mm (0 bis 999)", if col == "breite" { "Breite" } else { "Länge" })));
            }
        }
    }
    Ok(())
}

/// `Vorschub` (v9) as entered: empty is the nominal feed, else a percentage in
/// [`super::render::FEED_RANGE`], stored as a number.
pub(crate) fn check_feed(data: &mut crate::db::crud::Data) -> Result<()> {
    let Some(v) = data.get("vorschub") else { return Ok(()) };
    if matches!(v, Value::Null) || v.as_str().is_some_and(|t| t.trim().is_empty()) {
        data.insert("vorschub".into(), Value::Null);
        return Ok(());
    }
    let r = &super::render::FEED_RANGE;
    match v.as_f64() {
        Some(f) if r.contains(&f) => {
            data.insert("vorschub".into(), Value::Float(f));
            Ok(())
        }
        _ => Err(invalid(format!("Vorschub: Prozent des Sollwerts zwischen {} und {} (leer = 100)", r.start(), r.end()))),
    }
}

/// The printer a label of kind `art` goes to when none is asked for: the one
/// saved with the label, else the one meant for its kind; several meant for it:
/// the one with the label's medium (`medium`) set up, else an error naming them.
/// Never a guess: an office printer picked by chance would print a sheet of paper.
pub(crate) fn target(printers: &[Row], art: &str, saved: Option<i64>, medium: Option<i64>) -> Result<i64> {
    let active = |p: &&Row| p.int("aktiv") != Some(0);
    // a saved printer switched off or removed since: the one meant for the kind
    if let Some(p) = saved.and_then(|id| printers.iter().filter(active).find(|p| p.int("id") == Some(id))) {
        return p.int("id").ok_or_else(|| anyhow!("Drucker ohne ID"));
    }
    let meant: Vec<&Row> = printers.iter().filter(active).filter(|p| meant_for(p, art)).collect();
    let pick = match meant.as_slice() {
        [] => {
            return Err(invalid(format!(
                "Für {} ist kein Drucker festgelegt: in den Einstellungen → Etiketten beim Drucker unter Verwendung eintragen oder im Druckdialog wählen und merken",
                kind_name(art)
            )))
        }
        [one] => *one,
        many => {
            let with_medium: Vec<&&Row> = many.iter().filter(|p| medium.is_some() && p.int("medium_id") == medium).collect();
            match with_medium.as_slice() {
                [one] => **one,
                _ => {
                    let names: Vec<String> = many.iter().map(|p| format!("„{}“ (#{})", p.text("bezeichnung").unwrap_or_default(), p.int("id").unwrap_or(0))).collect();
                    return Err(invalid(format!(
                        "Für {} sind mehrere Drucker eingetragen ({}): Drucker wählen (im Druckdialog oder printer_id), das Medium angeben (medium_id), das bei genau einem davon eingerichtet ist, oder den Drucker beim Etikett merken",
                        kind_name(art),
                        names.join(", ")
                    )));
                }
            }
        }
    };
    pick.int("id").ok_or_else(|| anyhow!("Drucker ohne ID"))
}

/// The kind of label with its article, as it stands in a sentence
/// („für das Inhaltsetikett“, „für die Kanban-Karte“).
fn kind_name(art: &str) -> &'static str {
    match art {
        "inhalt" => "das Inhaltsetikett",
        "kiste" => "das Kistenetikett",
        "fach" => "die Fachetiketten",
        "projekt" => "das Projektetikett",
        "kanban" => "die Kanban-Karte",
        "reserve" => "das Reserve-Etikett",
        _ => "das Geräteetikett",
    }
}

fn owner_name(tabelle: &str) -> &'static str {
    match tabelle {
        "kiste" => "Kiste",
        "bauteilvariante" => "Variante",
        _ => "Projekt",
    }
}

async fn need_label_table(db: &Db) -> Result<()> {
    need_tables(db).await?;
    if !db.schema().await.has_table("elager_etikett") {
        return Err(invalid("Die Tabelle elager_etikett fehlt (ElagER-Erweiterung v4 nicht vollständig installiert)"));
    }
    Ok(())
}

/// Checks owner table and kind (`art` None: only the table).
fn check_kind(tabelle: &str, art: Option<&str>) -> Result<()> {
    let Some((_, kinds)) = LABEL_OWNERS.iter().find(|(t, _)| *t == tabelle) else {
        return Err(invalid(format!("Etiketten gibt es nur für Kisten, Projekte und Varianten, nicht für '{tabelle}'")));
    };
    match art {
        Some(a) if !kinds.contains(&a) => Err(invalid(format!("Unbekannte Etikettenart '{a}' für {} ({})", owner_name(tabelle), kinds.join(", ")))),
        _ => Ok(()),
    }
}

/// The labels set up for a box or project, with their medium.
pub async fn labels(db: &Db, tabelle: &str, ref_id: i64) -> Result<Vec<Row>> {
    need_label_table(db).await?;
    check_kind(tabelle, None)?;
    // the label's printer from v8 on (a read-only older database lacks the column)
    let (printer, join) = if db.schema().await.has_col("elager_etikett", "Drucker_ID") {
        ("e.Drucker_ID, d.Bezeichnung AS drucker", "LEFT JOIN elager_drucker d ON d.ID = e.Drucker_ID")
    } else {
        ("NULL AS drucker_id, NULL AS drucker", "")
    };
    db.query(
        "SELECT e.ID, e.Tabelle, e.Ref_ID, e.Art, e.Medium_ID, m.Bezeichnung AS medium, m.Serie, m.Breite AS medium_breite, \
         m.Laenge AS medium_laenge, e.Umriss, e.Breite, e.Hoehe, e.Info, {printer} FROM elager_etikett e {join} \
         LEFT JOIN elager_medium m ON m.ID = e.Medium_ID WHERE e.Tabelle = ? AND e.Ref_ID = ? \
         AND COALESCE(e.Ref_GUID, '') = COALESCE((SELECT o.IDGUID FROM {tabelle} o WHERE o.ID = ?), '') ORDER BY e.Art"
            .replace("{tabelle}", tabelle)
            .replace("{printer}", printer)
            .replace("{join}", join)
            .as_str(),
        &[Value::Text(tabelle.into()), Value::Int(ref_id), Value::Int(ref_id)],
    )
    .await
}

/// A label as entered: medium, outline, size, note. An absent field stays as
/// it is; `null` clears it.
#[derive(Debug, Default, serde::Deserialize)]
pub struct LabelInput {
    #[serde(default, deserialize_with = "some")]
    pub medium_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "some")]
    pub umriss: Option<Option<bool>>,
    #[serde(default, deserialize_with = "some")]
    pub breite: Option<Option<f64>>,
    #[serde(default, deserialize_with = "some")]
    pub hoehe: Option<Option<f64>>,
    #[serde(default, deserialize_with = "some")]
    pub info: Option<Option<String>>,
    /// The printer the label goes to (v8)
    #[serde(default, deserialize_with = "some")]
    pub drucker_id: Option<Option<i64>>,
}

/// A present field (also `null`) becomes `Some(..)`, an absent one stays `None`.
fn some<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(d: D) -> std::result::Result<Option<Option<T>>, D::Error> {
    Ok(Some(<Option<T> as serde::Deserialize>::deserialize(d)?))
}

/// Sets the label `art` of a box or project (creates it, or changes the
/// fields given). Returns its ID.
pub async fn save_label(db: &Db, actor: &super::Actor, tabelle: &str, ref_id: i64, art: &str, input: LabelInput) -> Result<i64> {
    need_label_table(db).await?;
    check_kind(tabelle, Some(art))?;
    if tabelle == "projekt" {
        super::projects::ensure_live(db, ref_id).await?;
    }
    for (name, v) in [("Breite", input.breite), ("Höhe", input.hoehe)] {
        if let Some(Some(x)) = v {
            if !(x.is_finite() && x > 0.0 && x <= 1000.0) {
                return Err(invalid(format!("{name} des Etiketts: mehr als 0 und höchstens 1000 mm")));
            }
        }
    }
    if let Some(Some(i)) = &input.info {
        if i.trim().chars().count() > 255 {
            return Err(invalid("Info: höchstens 255 Zeichen"));
        }
    }
    let mut tx = db.begin(&actor.user).await?;
    // exclusive lock on the owner: two saves of the same label do not both insert
    let owner = crate::db::crud::lock_row(&mut tx, tabelle, ref_id)
        .await?
        .ok_or_else(|| super::not_found(format!("{} #{ref_id} nicht gefunden", owner_name(tabelle))))?;
    let guid = text(&owner, "idguid");
    if let Some(Some(m)) = input.medium_id {
        if crate::db::crud::lock_ref(&mut tx, "elager_medium", m).await?.is_none() {
            return Err(super::not_found(format!("Medium #{m} nicht gefunden")));
        }
    }
    if let Some(Some(p)) = input.drucker_id {
        if !tx.schema.has_col("elager_etikett", "Drucker_ID") {
            return Err(invalid("Den Drucker eines Etiketts kennt erst die ElagER-Erweiterung v8"));
        }
        if crate::db::crud::lock_ref(&mut tx, "elager_drucker", p).await?.is_none() {
            return Err(super::not_found(format!("Drucker #{p} nicht gefunden")));
        }
    }
    let mut d = crate::db::crud::Data::new();
    let opt = |v: Option<Value>| v.unwrap_or(Value::Null);
    if let Some(v) = input.drucker_id {
        if tx.schema.has_col("elager_etikett", "Drucker_ID") {
            d.insert("drucker_id".into(), opt(v.map(Value::Int)));
        }
    }
    if let Some(v) = input.medium_id {
        d.insert("medium_id".into(), opt(v.map(Value::Int)));
    }
    if let Some(v) = input.umriss {
        d.insert("umriss".into(), opt(v.map(|b| Value::Int(b as i64))));
    }
    if let Some(v) = input.breite {
        d.insert("breite".into(), opt(v.map(Value::Float)));
    }
    if let Some(v) = input.hoehe {
        d.insert("hoehe".into(), opt(v.map(Value::Float)));
    }
    if let Some(v) = input.info {
        d.insert("info".into(), opt(v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(Value::Text)));
    }
    let key = [Value::Text(tabelle.into()), Value::Int(ref_id), Value::Text(art.into())];
    let existing = crate::db::crud::lock_where(&mut tx, "elager_etikett", "Tabelle = ? AND Ref_ID = ? AND Art = ?", &key).await?;
    // a row of an earlier owner with this ID (deleted outside ElagER) is dropped
    let mut current = None;
    for r in &existing {
        let Some(rid) = r.get("id").and_then(Value::as_i64) else { continue };
        if text(r, "ref_guid") == guid {
            current = Some(rid);
        } else {
            crate::db::crud::delete(&mut tx, "elager_etikett", rid).await?;
        }
    }
    let id = match current {
        Some(id) => {
            if !d.is_empty() {
                crate::db::crud::update(&mut tx, "elager_etikett", id, &d).await?;
            }
            id
        }
        None => {
            d.insert("tabelle".into(), Value::Text(tabelle.into()));
            d.insert("ref_id".into(), Value::Int(ref_id));
            d.insert("ref_guid".into(), guid.clone().map(Value::Text).unwrap_or(Value::Null));
            d.insert("art".into(), Value::Text(art.into()));
            crate::db::crud::insert(&mut tx, "elager_etikett", &d).await?
        }
    };
    tx.commit().await?;
    Ok(id)
}

/// Removes the label `art` of a box or project.
pub async fn delete_label(db: &Db, actor: &super::Actor, tabelle: &str, ref_id: i64, art: &str) -> Result<()> {
    need_label_table(db).await?;
    check_kind(tabelle, Some(art))?;
    let mut tx = db.begin(&actor.user).await?;
    let key = [Value::Text(tabelle.into()), Value::Int(ref_id), Value::Text(art.into())];
    let guid = crate::db::crud::get_tx(&mut tx, tabelle, ref_id).await?.and_then(|o| text(&o, "idguid"));
    let rows = crate::db::crud::lock_where(&mut tx, "elager_etikett", "Tabelle = ? AND Ref_ID = ? AND Art = ?", &key).await?;
    if !rows.iter().any(|r| text(r, "ref_guid") == guid) {
        return Err(super::not_found(format!("Für {} #{ref_id} ist {} nicht gespeichert", owner_name(tabelle), kind_name(art))));
    }
    for id in rows.iter().filter_map(|r| r.get("id").and_then(Value::as_i64)) {
        crate::db::crud::delete(&mut tx, "elager_etikett", id).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Which printer to ask (one set up, or a connection) and which medium is
/// needed (directly, or the one of a label of a box or project).
#[derive(Debug, Default, serde::Deserialize)]
pub struct CheckRequest {
    pub drucker_id: Option<i64>,
    pub anschluss: Option<String>,
    pub adresse: Option<String>,
    pub medium_id: Option<i64>,
    /// 'kiste' or 'projekt', with ref_id and art
    pub tabelle: Option<String>,
    pub ref_id: Option<i64>,
    pub art: Option<String>,
}

/// Result of [`check_loaded`]: `ok` only if the printer is ready and holds the
/// medium needed.
#[derive(Debug, Serialize)]
pub struct CheckReport {
    pub ok: bool,
    pub meldung: String,
    /// The medium needed (row of elager_medium)
    pub erwartet: Row,
    /// What the printer reports
    pub eingelegt: StatusReport,
}

/// Asks the printer and compares its medium with the one needed: before a
/// print, so a label does not come out on the wrong tape.
pub async fn check_loaded(db: &Db, req: &CheckRequest) -> Result<CheckReport> {
    need_tables(db).await?;
    let mut drucker = None;
    let (anschluss, adresse) = match req.drucker_id {
        Some(id) => {
            let p = crate::db::crud::get(db, "elager_drucker", id).await?.ok_or_else(|| super::not_found(format!("Drucker #{id} nicht gefunden")))?;
            drucker = text(&p, "bezeichnung");
            (text(&p, "anschluss").unwrap_or_default(), text(&p, "adresse").unwrap_or_default())
        }
        None => match (&req.anschluss, &req.adresse) {
            (Some(a), Some(b)) if !a.trim().is_empty() && !b.trim().is_empty() => (a.trim().to_string(), b.trim().to_string()),
            _ => return Err(invalid("drucker_id oder anschluss + adresse angeben")),
        },
    };
    let mut fuer = String::new();
    let medium_id = match (req.medium_id, req.tabelle.as_deref(), req.ref_id) {
        (Some(m), _, _) => m,
        (None, Some(t), Some(r)) => {
            let art = req.art.as_deref().ok_or_else(|| invalid("Etikettenart (art) angeben"))?;
            check_kind(t, Some(art))?;
            let owner = crate::db::crud::get(db, t, r).await?.ok_or_else(|| super::not_found(format!("{} #{r} nicht gefunden", owner_name(t))))?;
            let name = text(&owner, "bezeichnung").unwrap_or_else(|| format!("#{r}"));
            fuer = format!(" für {} von „{name}“", kind_name(art));
            let label = labels(db, t, r).await?.into_iter().find(|l| text(l, "art").as_deref() == Some(art));
            match label.as_ref().and_then(|l| l.get("medium_id")).and_then(Value::as_i64) {
                Some(m) => m,
                None => return Err(invalid(format!("Kein Medium{fuer} festgelegt"))),
            }
        }
        _ => return Err(invalid("medium_id oder tabelle + ref_id + art angeben")),
    };
    let erwartet = crate::db::crud::get(db, "elager_medium", medium_id)
        .await?
        .ok_or_else(|| super::not_found(format!("Medium #{medium_id} nicht gefunden")))?;
    let eingelegt = status(db, &anschluss, &adresse).await?;
    let (ok, meldung) = judge(&eingelegt.status, &erwartet, drucker.as_deref(), &fuer);
    Ok(CheckReport { ok, meldung, erwartet, eingelegt })
}

/// Verdict and message of [`check_loaded`].
fn judge(s: &Status, erwartet: &Row, drucker: Option<&str>, fuer: &str) -> (bool, String) {
    let num = |k: &str| erwartet.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let soll = format!(
        "{} ({})",
        text(erwartet, "bezeichnung").unwrap_or_default(),
        size_text(num("breite"), num("laenge"), &text(erwartet, "art").unwrap_or_default())
    );
    let wer = drucker.map(str::to_string).unwrap_or_else(|| s.modell.clone());
    if !medium_fits(s, erwartet) {
        let ist = if s.medium.breite == 0 {
            "kein Medium".to_string()
        } else {
            format!("{} {}", s.serie, size_text(s.medium.breite as f64, s.medium.laenge as f64, &s.medium.art))
        };
        (false, format!("Im {wer} liegt {ist}, gebraucht wird {soll}{fuer}"))
    } else if !s.fehler.is_empty() {
        (false, format!("{wer}: {} – das richtige Medium {soll} liegt ein", s.fehler.join(", ")))
    } else {
        (true, format!("Im {wer} liegt das richtige Medium {soll}{fuer}"))
    }
}

// ---------------------------------------------------------------------------
// Printing
// ---------------------------------------------------------------------------

/// A label to print: the printer set up, the medium needed (directly, the one
/// of a box/project label, or else the printer's own) and what the label
/// shows. The server draws it for the medium loaded (clients send no bitmaps).
#[derive(Debug, serde::Deserialize)]
pub struct PrintRequest {
    pub drucker_id: i64,
    pub medium_id: Option<i64>,
    pub tabelle: Option<String>,
    pub ref_id: Option<i64>,
    pub art: Option<String>,
    /// The whole set this many times
    #[serde(default)]
    pub copies: Option<i64>,
    /// Cutting: "jedes" (after every label, the default), "alle" (every
    /// `schnitt_alle` labels), "ende" (only after the last) or "kein" (none;
    /// on PT chain printing, the last label stays in the printer)
    #[serde(default)]
    pub schnitt: Option<String>,
    #[serde(default)]
    pub schnitt_alle: Option<i64>,
    /// PT with a half cutter: cuts between the labels only through the tape
    /// (with "ende" or "kein": the labels stay on one strip)
    #[serde(default)]
    pub halbschnitt: bool,
    /// The label, laid out for the medium loaded, see [`super::render`];
    /// compartment labels give several pages, each printed and cut on its own
    pub etikett: super::render::Job,
    /// More labels after it in the same job (several Kanban cards): one
    /// connection, so a busy printer does not refuse the later ones
    #[serde(skip)]
    pub weitere: Vec<super::render::Job>,
}

/// PT models with a half cutter.
const PT_HALF_CUT: &[u8] = &[0x65, 0x68, 0x76];

/// The cut asked for, checked against the printer.
fn cut_of(req: &PrintRequest, serie: &str, model_code: u8, model: &str) -> Result<raster::Cut> {
    let (every, at_end) = match req.schnitt.as_deref().map(str::trim).unwrap_or("jedes") {
        "" | "jedes" => (1, true),
        "alle" => match req.schnitt_alle {
            Some(n) if (1..=255).contains(&n) => (n as u8, true),
            _ => return Err(invalid("Schnitt alle N Etiketten: N zwischen 1 und 255 angeben (schnitt_alle)")),
        },
        "ende" => (0, true),
        "kein" => (0, false),
        x => return Err(invalid(format!("Unbekannte Schnittart „{x}“ (jedes, alle, ende, kein)"))),
    };
    let mut every = every;
    if req.halbschnitt {
        if serie != "PT" || !PT_HALF_CUT.contains(&model_code) {
            return Err(invalid(format!("{model} hat keinen Halbschnitt (nur PT-E550W, P750W, P710BT)")));
        }
        // The printer half-cuts where its auto cut would cut between labels, so
        // the auto cut has to be on (tried on a PT-P750W: with it off, the half
        // cut flag alone gave full cuts). "ende"/"kein" only decide the last cut.
        if every > 1 {
            return Err(invalid("Halbschnitt legt alle Etiketten eines Auftrags auf einen Streifen: Schnitt „ende“ oder „kein“ wählen, nicht „alle N“"));
        }
        if every == 0 {
            every = 1;
        }
    }
    Ok(raster::Cut { every, at_end, half: req.halbschnitt })
}

/// How dark the medium is printed (its setting `kraeftig`): 0 normal; 1 every
/// spot heated twice (QL high resolution, rows doubled); 2 and 3 also strokes
/// 1 or 2 dots thicker on every side. Unset: 3 for cardboard and media to be
/// cut out (tried on DK-N55224 at the QL-720NW), else 0.
fn dense_print(medium: &Row) -> u32 {
    match medium.get("kraeftig").and_then(Value::as_i64) {
        Some(k) => k.clamp(0, 3) as u32,
        None if text(medium, "material").is_some_and(|m| m.to_lowercase().contains("karton"))
            || medium.get("ausschneiden").and_then(Value::as_i64) == Some(1) => 3,
        None => 0,
    }
}

#[derive(Debug, Serialize)]
pub struct PrintReport {
    pub meldung: String,
    /// Layout warning of a label drawn on the server (e.g. card too small for its code)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
    /// How many times the whole set was sent
    pub kopien: u8,
    /// Bytes sent to the printer
    pub bytes: usize,
}

/// Printable area of a printer's loaded medium: what the bitmap must match.
#[derive(Debug, Serialize)]
pub struct PrintArea {
    pub serie: String,
    pub dots: u32,
    pub length: Option<u32>,
    pub dpi: u32,
    /// Medium width and length in mm (a sheet of paper is wider than any tape)
    pub breite: u16,
    pub laenge: u16,
}

pub fn area_of(s: &Status) -> Result<PrintArea> {
    area_for(&s.serie, s.medium.breite as f64, s.medium.laenge as f64)
}

fn area_for(serie: &str, breite: f64, laenge: f64) -> Result<PrintArea> {
    let g = raster::geometry(serie, breite, laenge).map_err(|e| invalid(format!("{e:#}")))?;
    Ok(PrintArea { serie: serie.to_string(), dots: g.dots, length: g.length, dpi: g.dpi, breite: g.width_mm.into(), laenge: g.length_mm.into() })
}

/// The print area of a medium from the table (series, width, length), so a
/// label can be laid out for it before it is loaded.
pub async fn medium_area(db: &Db, id: i64) -> Result<PrintArea> {
    need_tables(db).await?;
    let m = crate::db::crud::get(db, "elager_medium", id).await?.ok_or_else(|| super::not_found(format!("Medium #{id} nicht gefunden")))?;
    if let Some(p) = super::sheet::paper_of(&m) {
        use super::render::dots;
        let dpi = super::sheet::DPI;
        return Ok(PrintArea { serie: super::render::SHEET.into(), dots: dots(p.w, dpi), length: Some(dots(p.h, dpi)), dpi, breite: p.w.round() as u16, laenge: p.h.round() as u16 });
    }
    let serie = text(&m, "serie").unwrap_or_default().to_uppercase();
    let num = |k: &str| m.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    if num("breite") <= 0.0 {
        return Err(invalid(format!("Medium {} hat keine Breite", text(&m, "bezeichnung").unwrap_or_default())));
    }
    area_for(&serie, num("breite"), num("laenge"))
}

/// Prints a label after checking that the medium needed is loaded: a wrong
/// tape, an open cover or a missing medium refuses the job with the reason.
pub async fn print(db: &Db, req: &PrintRequest) -> Result<PrintReport> {
    need_tables(db).await?;
    if let (Some("projekt"), Some(id)) = (req.tabelle.as_deref(), req.ref_id) {
        super::projects::ensure_live(db, id).await?;
    }
    let p = crate::db::crud::get(db, "elager_drucker", req.drucker_id)
        .await?
        .ok_or_else(|| super::not_found(format!("Drucker #{} nicht gefunden", req.drucker_id)))?;
    // an office printer: on a sheet of paper, through CUPS
    if super::sheet::is_sheet_printer(&p) {
        return super::sheet::print(db, &p, req).await;
    }
    let medium_id = match (req.medium_id, &req.tabelle) {
        (Some(m), _) => Some(m),
        (None, Some(_)) => None,
        (None, None) => p.get("medium_id").and_then(Value::as_i64),
    };
    if medium_id.is_none() && req.tabelle.is_none() {
        return Err(invalid("Welches Medium? medium_id angeben oder dem Drucker ein Medium zuordnen"));
    }
    let check = check_loaded(
        db,
        &CheckRequest {
            drucker_id: Some(req.drucker_id),
            anschluss: None,
            adresse: None,
            medium_id,
            tabelle: req.tabelle.clone(),
            ref_id: req.ref_id,
            art: req.art.clone(),
        },
    )
    .await?;
    if !check.ok {
        return Err(super::conflict(check.meldung));
    }
    let s = &check.eingelegt.status;
    if s.serie == "PT" && !PT_MODELS.iter().any(|(c, _)| *c == s.modell_code) {
        return Err(invalid(format!("Auf {} druckt ElagER nicht: unterstützt sind PT-Drucker mit 180 dpi (PT-P700, P750W, E550W, P710BT, E500, H500)", s.modell)));
    }
    if s.medium.art.starts_with("schrumpfschlauch") || text(&check.erwartet, "art").is_some_and(|a| a.eq_ignore_ascii_case("hse")) {
        return Err(invalid("Schrumpfschlauch druckt ElagER noch nicht (andere Druckfläche als TZe-Band)"));
    }
    // a two-colour roll only: tapes printing red alone (TZe-222) print as usual
    if text(&check.erwartet, "druckfarben").is_some_and(|f| f.trim().eq_ignore_ascii_case("schwarz-rot")) {
        return Err(invalid("Zweifarbige Rollen (schwarz-rot) druckt ElagER noch nicht"));
    }
    let g = raster::geometry(&s.serie, s.medium.breite as f64, s.medium.laenge as f64).map_err(|e| invalid(format!("{e:#}")))?;
    let level = dense_print(&check.erwartet);
    // laid out for the medium loaded (checked above to be the one needed)
    let mut warn = None;
    let mut imgs = Vec::new();
    // the PT's own feed (v9): lengths along the tape stretched to match
    let vorschub = p.float("vorschub");
    for job in std::iter::once(&req.etikett).chain(&req.weitere) {
        let job = super::render::feed_corrected(job, vorschub, s.serie == "PT");
        let r = render_blocking(job, s.serie.clone(), g.dots, g.length, g.dpi, level.saturating_sub(1)).await?;
        warn = warn.or(r.warn);
        for m in &r.send {
            imgs.push(raster::Bitmap::new(m.w, m.h, m.bits()).map_err(|e| invalid(format!("{e:#}")))?);
        }
        if imgs.len() > 500 {
            return Err(invalid("Höchstens 500 Etiketten in einem Auftrag"));
        }
    }
    let warnung = warn.map(warning_text);
    if imgs.is_empty() {
        return Err(invalid("Das Etikett hat nichts zu drucken (keine Fächer gewählt?)"));
    }
    if imgs.len() * req.copies.unwrap_or(1).clamp(1, 50) as usize > 500 {
        return Err(invalid("Höchstens 500 Etiketten in einem Auftrag"));
    }
    let copies = req.copies.unwrap_or(1).clamp(1, 50) as u8;
    let imgs: Vec<raster::Bitmap> = imgs.iter().map(|i| i.thicken(level.saturating_sub(1))).collect();
    let cut = cut_of(req, &s.serie, s.modell_code, &s.modell)?;
    let job = match s.serie.as_str() {
        "QL" => raster::ql_job(&imgs, &g, copies, level > 0, cut),
        _ => raster::pt_job(&imgs, &g, copies, cut),
    }
    .map_err(|e| invalid(format!("{e:#}")))?;
    let (anschluss, adresse) = (text(&p, "anschluss").unwrap_or_default(), text(&p, "adresse").unwrap_or_default());
    let bytes = job.len();
    tokio::task::spawn_blocking(move || Conn::open_waiting(&anschluss, &adresse)?.send(&job))
        .await?
        .map_err(|e| invalid(format!("Senden an den Drucker fehlgeschlagen: {e:#}")))?;
    let name = text(&p, "bezeichnung").unwrap_or_default();
    let total = imgs.len() * copies as usize;
    let what = if total == 1 { "1 Etikett".to_string() } else { format!("{total} Etiketten") };
    Ok(PrintReport { meldung: format!("{what} an {name} gesendet"), warnung, kopien: copies, bytes })
}

/// Draws a label on a blocking thread: large jobs take a while and must not
/// stall the server.
async fn render_blocking(job: super::render::Job, serie: String, dots: u32, length: Option<u32>, dpi: u32, spread: u32) -> Result<super::render::Rendered> {
    let _permit = super::render::DRAWING.acquire().await?;
    tokio::task::spawn_blocking(move || super::render::render(&job, super::render::Geometry { serie: &serie, dots, length, dpi }, spread))
        .await?
        .map_err(|e| invalid(format!("{e:#}")))
}

pub(crate) fn warning_text(w: &str) -> String {
    match w {
        "barcode" => "Die Karte ist für Text und Barcode zu klein: Barcode ohne ausreichende Ruhezone oder Zeilen weggelassen – längeres oder breiteres Medium wählen".into(),
        "qr" => "Das Etikett ist für den QR-Code zu niedrig: Code weggelassen – höheres Medium wählen (z. B. DK-11204, 17 mm)".into(),
        "qr_text" => "Das Etikett ist für den QR-Code und alle Zeilen zu niedrig: Code und Zeilen weggelassen – höheres Medium wählen".into(),
        "text" => "Das Etikett ist für alle Zeilen zu klein: Zeilen oder Hinweis gekürzt bzw. weggelassen – längeres oder breiteres Medium wählen".into(),
        super::sheet::SHRUNK => "Größer als das Papier: auf die ganze Seite (quer) verkleinert, mit Umriss".into(),
        w => w.into(),
    }
}

/// One page of a preview: as the printer prints it (thickened on pale media).
#[derive(Debug, Serialize)]
pub struct PreviewPage {
    pub width: u32,
    pub height: u32,
    /// PNG, base64
    pub png: String,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub seiten: Vec<PreviewPage>,
    /// Compartment labels: where each sits in the pages (for picking)
    pub at: Vec<super::render::At>,
    pub warnung: Option<String>,
    pub dpi: u32,
    /// Printable dots across the tape and, for endless tape, the length used
    pub dots: u32,
    pub laenge: u32,
}

/// The preview on a printer: an office printer draws sheets (its medium's
/// paper, else A4), a label printer the medium given or its own.
pub async fn preview_on(db: &Db, printer_id: i64, medium_id: Option<i64>, job: &super::render::Job) -> Result<Preview> {
    need_tables(db).await?;
    let p = crate::db::crud::get(db, "elager_drucker", printer_id).await?.ok_or_else(|| super::not_found(format!("Drucker #{printer_id} nicht gefunden")))?;
    let medium = medium_id.or_else(|| p.get("medium_id").and_then(Value::as_i64));
    if super::sheet::is_sheet_printer(&p) {
        return super::sheet::preview(db, medium, job).await;
    }
    preview(db, medium.ok_or_else(|| invalid("Welches Medium? medium_id angeben oder dem Drucker ein Medium zuordnen"))?, job).await
}

/// Draws a label for a medium without printing (the preview of the print dialog).
pub async fn preview(db: &Db, medium_id: i64, job: &super::render::Job) -> Result<Preview> {
    use base64::Engine;
    need_tables(db).await?;
    let m = crate::db::crud::get(db, "elager_medium", medium_id).await?.ok_or_else(|| super::not_found(format!("Medium #{medium_id} nicht gefunden")))?;
    if super::sheet::paper_of(&m).is_some() {
        return super::sheet::preview(db, Some(medium_id), job).await;
    }
    let area = medium_area(db, medium_id).await?;
    let spread = dense_print(&m).saturating_sub(1);
    let mut r = render_blocking(job.clone(), area.serie.clone(), area.dots, area.length, area.dpi, spread).await?;
    let (at, warn) = (std::mem::take(&mut r.at), r.warn);
    let pt = area.serie == "PT";
    let (seiten, laenge) = tokio::task::spawn_blocking(move || -> Result<(Vec<PreviewPage>, u32)> {
        let seiten = r
            .shown
            .iter()
            .map(|m| Ok(PreviewPage { width: m.w, height: m.h, png: base64::engine::general_purpose::STANDARD.encode(m.png()?) }))
            .collect::<Result<Vec<_>>>()?;
        // along the tape: the longest page (PT pages run across the screen)
        let laenge = r.shown.iter().map(|m| if pt { m.w } else { m.h }).max().unwrap_or(0);
        Ok((seiten, laenge))
    })
    .await??;
    Ok(Preview { seiten, at, warnung: warn.map(warning_text), dpi: area.dpi, dots: area.dots, laenge })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_is_a_plausible_percentage() {
        let f = |v: Value| {
            let mut d = crate::db::crud::Data::new();
            d.insert("vorschub".into(), v);
            check_feed(&mut d).map(|_| d["vorschub"].clone())
        };
        assert_eq!(f(Value::Text("98,3".into())).unwrap(), Value::Float(98.3));
        assert_eq!(f(Value::Text(" ".into())).unwrap(), Value::Null);
        assert_eq!(f(Value::Int(100)).unwrap(), Value::Float(100.0));
        assert!(f(Value::Float(9.83)).is_err() && f(Value::Text("viel".into())).is_err());
    }

    fn reply(series: u8, model: u8, width: u8, kind: u8, length: u8) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[..8].copy_from_slice(&[0x80, 0x20, 0x42, series, model, 0x30, 0x04, 0x00]);
        b[10] = width;
        b[11] = kind;
        b[17] = length;
        b
    }

    #[test]
    fn parses_ql_and_pt() {
        let s = parse_status(&reply(0x34, 0x41, 62, 0x0a, 0)).unwrap();
        assert_eq!((s.serie.as_str(), s.modell.as_str()), ("QL", "QL-820NWB"));
        assert_eq!((s.medium.breite, s.medium.laenge, s.medium.art.as_str()), (62, 0, "endlos"));
        assert!(s.fehler.is_empty());
        assert_eq!(s.phase, "bereit");
        assert_eq!(s.medium.bandfarbe, None);

        let mut b = reply(0x30, 0x68, 12, 0x01, 0);
        b[24] = 0x01;
        b[25] = 0x08;
        b[9] = 0x10;
        let s = parse_status(&b).unwrap();
        assert_eq!((s.serie.as_str(), s.modell.as_str()), ("PT", "PT-P750W"));
        assert_eq!(s.medium.art, "tze");
        assert_eq!(s.medium.bandfarbe.as_deref(), Some("weiß"));
        assert_eq!(s.medium.textfarbe.as_deref(), Some("schwarz"));
        assert_eq!(s.fehler, vec!["Deckel offen".to_string()]);

        let s = parse_status(&reply(0x34, 0x38, 17, 0x0b, 54)).unwrap();
        assert_eq!((s.modell.as_str(), s.medium.art.as_str(), s.medium.laenge), ("QL-800", "gestanzt", 54));
    }

    #[test]
    fn refuses_garbage() {
        assert!(parse_status(&[0x80, 0x20]).is_err());
        let mut b = reply(0x34, 0x41, 62, 0x0a, 0);
        b[2] = 0x41;
        assert!(parse_status(&b).is_err());
        b[2] = 0x42;
        b[3] = 0x99;
        assert!(parse_status(&b).is_err());
    }

    /// The label tables on each backend: created by the v4 statements (twice:
    /// idempotent), edited through the generic endpoints, listed with their
    /// medium; a medium in use cannot be deleted. SQLite always; PostgreSQL /
    /// MySQL against a disposable database in `ELAGER_TEST_LABEL_URL`.
    #[tokio::test]
    async fn label_tables_crud() {
        let dir = tempfile::tempdir().unwrap();
        let mut dbs = vec![crate::db::test_db(dir.path()).await];
        if let Ok(url) = std::env::var("ELAGER_TEST_LABEL_URL") {
            let db = Db::connect(crate::db::ConnectOptions { url, readonly: false, create: false }).await.unwrap();
            db.execute_raw("DROP TABLE IF EXISTS elager_etikett").await.unwrap();
            db.execute_raw("DROP TABLE IF EXISTS elager_drucker").await.unwrap();
            db.execute_raw("DROP TABLE IF EXISTS elager_medium").await.unwrap();
            dbs.push(db);
        }
        for db in dbs {
            for _ in 0..2 {
                for st in crate::db::ddl::label_statements(db.backend) {
                    let r = db.execute_raw(&st).await;
                    // MySQL: the index statement fails once the index exists
                    assert!(r.is_ok() || st.starts_with(crate::db::ddl::TRY), "{st}: {r:?}");
                }
            }
            db.reload_schema().await.unwrap();
            assert!(available(&db).await, "{}", db.backend.name());
            let actor = super::super::Actor::new("test");
            let save = |t: &'static str, id: Option<i64>, v: serde_json::Value| {
                let db = db.clone();
                let actor = actor.clone();
                async move { super::super::misc::generic_save(&db, &actor, t, id, crate::db::crud::data_from_json(&v).unwrap()).await }
            };
            let m = save("elager_medium", None, serde_json::json!({"bezeichnung": "DK-N55224", "serie": "QL", "art": "endlos", "breite": 54, "klebend": 0, "ausschneiden": 1, "umriss": 1})).await.unwrap();
            let p = save("elager_drucker", None, serde_json::json!({"bezeichnung": "QL-720NW", "serie": "QL", "modell": "QL-720NW", "anschluss": "netz", "adresse": "192.168.24.174", "medium_id": m, "aktiv": 1})).await.unwrap();
            save("elager_medium", Some(m), serde_json::json!({"farbe": "schwarz auf weiß"})).await.unwrap();
            let list = printers(&db).await.unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].get("medium").and_then(Value::to_text).as_deref(), Some("DK-N55224"));
            assert_eq!(list[0].get("id").and_then(Value::as_i64), Some(p));
            let md = media(&db).await.unwrap();
            assert_eq!(md[0].get("farbe").and_then(Value::to_text).as_deref(), Some("schwarz auf weiß"));
            assert!(md[0].get("idguid").is_none(), "maintenance fields are not listed");
            let row = crate::db::crud::get(&db, "elager_medium", m).await.unwrap().unwrap();
            assert!(row.get("idguid").and_then(Value::to_text).is_some_and(|g| g.starts_with('{')), "{}", db.backend.name());
            let e = super::super::misc::generic_delete(&db, &actor, "elager_medium", m).await.unwrap_err();
            assert!(e.to_string().contains("Drucker"), "{e}");
            super::super::misc::generic_delete(&db, &actor, "elager_drucker", p).await.unwrap();
            super::super::misc::generic_delete(&db, &actor, "elager_medium", m).await.unwrap();
        }
    }

    #[test]
    fn busy_printer_is_waited_for() {
        // a port that refuses at first (nothing listens), then accepts: as a QL
        // does while it prints an earlier job
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let later = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            let l = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
            let (mut c, _) = l.accept().unwrap();
            let mut got = Vec::new();
            c.read_to_end(&mut got).unwrap();
            got
        });
        let t = Instant::now();
        let mut conn = Conn::open_waiting("netz", &format!("127.0.0.1:{port}")).unwrap();
        conn.send(b"job").unwrap();
        drop(conn);
        assert_eq!(later.join().unwrap(), b"job");
        assert!(t.elapsed() >= Duration::from_secs(1));
        // a status request does not wait: refused at once
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let t = Instant::now();
        assert!(Conn::open("netz", &format!("127.0.0.1:{free}")).is_err());
        // Windows retries a refused SYN for about 2 s
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    /// Where a label goes: Verwendung checked, the saved printer, never a guess.
    #[tokio::test]
    async fn target_printer_and_usage() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        for st in crate::db::ddl::label_statements(db.backend) {
            let r = db.execute_raw(&st).await;
            assert!(r.is_ok() || st.starts_with(crate::db::ddl::TRY), "{st}: {r:?}");
        }
        db.reload_schema().await.unwrap();
        let actor = super::super::Actor::new("test");
        let save = |id: Option<i64>, v: serde_json::Value| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::generic_save(&db, &actor, "elager_drucker", id, crate::db::crud::data_from_json(&v).unwrap()).await }
        };
        let laser = save(None, serde_json::json!({"bezeichnung": "Laser", "serie": "A4", "anschluss": "cups", "adresse": "Q", "aktiv": 1, "verwendung": "Inhalt"})).await.unwrap();
        let ql = save(None, serde_json::json!({"bezeichnung": "QL", "serie": "QL", "anschluss": "netz", "adresse": "192.0.2.1", "aktiv": 1})).await.unwrap();
        // stored checked: known kinds, lower case, in order, once
        let ql_use = save(Some(ql), serde_json::json!({"verwendung": "kanban; fach,kanban kiste"})).await;
        assert!(ql_use.is_ok());
        let row = crate::db::crud::get(&db, "elager_drucker", ql).await.unwrap().unwrap();
        assert_eq!(row.text("verwendung").as_deref(), Some("kiste,fach,kanban"));
        assert!(save(Some(ql), serde_json::json!({"verwendung": "bauteil"})).await.err().is_some_and(|e| e.to_string().contains("keine Etikettenart")));
        // the laser keeps its own kind when saved again
        assert!(save(Some(laser), serde_json::json!({"verwendung": "inhalt"})).await.is_ok());

        let all = printers(&db).await.unwrap();
        assert_eq!(target(&all, "kanban", None, None).unwrap(), ql);
        assert_eq!(target(&all, "inhalt", None, None).unwrap(), laser);
        // saved with the label: that one, even against the kind
        assert_eq!(target(&all, "kanban", Some(laser), None).unwrap(), laser);
        // a saved printer removed since: the one meant for the kind
        assert_eq!(target(&all, "kanban", Some(9999), None).unwrap(), ql);
        // nothing meant for it: an error, never the first printer
        assert!(target(&all, "projekt", None, None).err().is_some_and(|e| e.to_string().contains("kein Drucker festgelegt")));
        // a kind on several printers: the label's medium decides, else an error naming them
        let pt = save(None, serde_json::json!({"bezeichnung": "PT", "serie": "PT", "anschluss": "netz", "adresse": "192.0.2.2", "aktiv": 1, "verwendung": "kanban,fach"})).await.unwrap();
        let mut tx = db.begin("test").await.unwrap();
        let tze = crate::db::crud::insert(&mut tx, "elager_medium", &crate::data! {"bezeichnung" => "TZe-231", "serie" => "PT", "breite" => 12}).await.unwrap();
        tx.commit().await.unwrap();
        save(Some(pt), serde_json::json!({"medium_id": tze})).await.unwrap();
        let all = printers(&db).await.unwrap();
        assert_eq!(target(&all, "kanban", None, Some(tze)).unwrap(), pt);
        assert!(target(&all, "kanban", None, None).err().is_some_and(|e| e.to_string().contains("mehrere Drucker") && e.to_string().contains("„PT“")));
        assert!(target(&all, "kanban", None, Some(9999)).is_err());
        assert_eq!(target(&all, "kanban", Some(ql), None).unwrap(), ql);
        assert!(target(&all, "fach", None, None).is_err());
        // both with the same medium: still not unique, an error
        save(Some(ql), serde_json::json!({"medium_id": tze})).await.unwrap();
        let all = printers(&db).await.unwrap();
        assert!(target(&all, "kanban", None, Some(tze)).err().is_some_and(|e| e.to_string().contains("mehrere Drucker")));
        save(Some(ql), serde_json::json!({"medium_id": null})).await.unwrap();
        save(Some(pt), serde_json::json!({"verwendung": "fach"})).await.unwrap();
        // switched off: not taken, a saved one falls back to the one meant for the kind
        save(Some(ql), serde_json::json!({"aktiv": 0})).await.unwrap();
        let all = printers(&db).await.unwrap();
        assert!(target(&all, "kanban", None, None).is_err());
        assert!(target(&all, "kanban", Some(ql), None).is_err());
        assert_eq!(target(&all, "inhalt", Some(ql), None).unwrap(), laser);

        // the label keeps its printer; null clears it
        let mut tx = db.begin("test").await.unwrap();
        let b = crate::db::crud::insert(&mut tx, "bauteil", &crate::data! {"tree_typ_id" => 0, "bezeichnung" => "R"}).await.unwrap();
        let v = crate::db::crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "bezeichnung" => "0603"}).await.unwrap();
        tx.commit().await.unwrap();
        let input = |v: serde_json::Value| serde_json::from_value::<LabelInput>(v).unwrap();
        save_label(&db, &actor, "bauteilvariante", v, "kanban", input(serde_json::json!({"drucker_id": ql}))).await.unwrap();
        let l = labels(&db, "bauteilvariante", v).await.unwrap();
        assert_eq!((l[0].int("drucker_id"), l[0].text("drucker").as_deref()), (Some(ql), Some("QL")));
        assert!(save_label(&db, &actor, "bauteilvariante", v, "kanban", input(serde_json::json!({"drucker_id": 9999}))).await.is_err());
        save_label(&db, &actor, "bauteilvariante", v, "kanban", input(serde_json::json!({"drucker_id": null}))).await.unwrap();
        assert_eq!(labels(&db, "bauteilvariante", v).await.unwrap()[0].int("drucker_id"), None);
        // deleting the printer frees its labels: a new printer with the same ID gets none
        save_label(&db, &actor, "bauteilvariante", v, "kanban", input(serde_json::json!({"drucker_id": ql}))).await.unwrap();
        super::super::misc::generic_delete(&db, &actor, "elager_drucker", ql).await.unwrap();
        assert_eq!(labels(&db, "bauteilvariante", v).await.unwrap()[0].int("drucker_id"), None);
    }

    /// Labels of a box and a project: upsert by kind, partial changes, wrong
    /// kinds refused, a medium in use not deletable, removed with the box; the
    /// verdict of the check for the right, a wrong and no medium.
    #[tokio::test]
    async fn labels_and_check() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        for st in crate::db::ddl::label_statements(db.backend) {
            // a TRY statement (v5 column on a fresh table) may fail
            let r = db.execute_raw(&st).await;
            assert!(r.is_ok() || st.starts_with(crate::db::ddl::TRY), "{st}: {r:?}");
        }
        db.reload_schema().await.unwrap();
        let actor = super::super::Actor::new("test");
        let gen = |t: &'static str, v: serde_json::Value| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::generic_save(&db, &actor, t, None, crate::db::crud::data_from_json(&v).unwrap()).await.unwrap() }
        };
        let m = gen("elager_medium", serde_json::json!({"bezeichnung": "DK-N55224", "serie": "QL", "art": "endlos", "breite": 54})).await;
        let k = gen("kiste", serde_json::json!({"bezeichnung": "Sortierbox rot 1"})).await;
        let mut tx = db.begin("test").await.unwrap();
        let p = crate::db::crud::insert(&mut tx, "projekt", &crate::data! {"bezeichnung" => "Netzteil"}).await.unwrap();
        tx.commit().await.unwrap();

        let input = |v: serde_json::Value| serde_json::from_value::<LabelInput>(v).unwrap();
        let id = save_label(&db, &actor, "kiste", k, "inhalt", input(serde_json::json!({"medium_id": m, "umriss": true, "breite": 50}))).await.unwrap();
        // same kind again: the same row, only the fields given change
        let id2 = save_label(&db, &actor, "kiste", k, "inhalt", input(serde_json::json!({"hoehe": 80.5, "breite": null}))).await.unwrap();
        assert_eq!(id, id2);
        save_label(&db, &actor, "projekt", p, "projekt", input(serde_json::json!({"medium_id": m}))).await.unwrap();
        let l = labels(&db, "kiste", k).await.unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].get("medium").and_then(Value::to_text).as_deref(), Some("DK-N55224"));
        assert_eq!(l[0].get("umriss").and_then(Value::as_i64), Some(1));
        assert_eq!(l[0].get("breite").and_then(Value::as_f64), None);
        assert_eq!(l[0].get("hoehe").and_then(Value::as_f64), Some(80.5));
        assert_eq!(labels(&db, "projekt", p).await.unwrap().len(), 1);
        // a variant carries its Kanban card
        let mut tx = db.begin("test").await.unwrap();
        let b = crate::db::crud::insert(&mut tx, "bauteil", &crate::data! {"tree_typ_id" => 0, "bezeichnung" => "SS16"}).await.unwrap();
        let v = crate::db::crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "bezeichnung" => "SMA"}).await.unwrap();
        tx.commit().await.unwrap();
        save_label(&db, &actor, "bauteilvariante", v, "kanban", input(serde_json::json!({"medium_id": m, "hoehe": 45}))).await.unwrap();
        assert_eq!(labels(&db, "bauteilvariante", v).await.unwrap().len(), 1);
        assert!(save_label(&db, &actor, "bauteilvariante", v, "fach", LabelInput::default()).await.is_err());
        // deleting the variant takes its card along
        super::super::parts::delete_variant(&db, &actor, v).await.unwrap();
        assert!(db.query("SELECT ID FROM elager_etikett WHERE Tabelle = 'bauteilvariante' AND Ref_ID = ?", &[Value::Int(v)]).await.unwrap().is_empty());
        // and deleting the part takes the cards of all its variants
        let mut tx = db.begin("test").await.unwrap();
        let v2 = crate::db::crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "bezeichnung" => "SMB"}).await.unwrap();
        tx.commit().await.unwrap();
        save_label(&db, &actor, "bauteilvariante", v2, "kanban", input(serde_json::json!({"medium_id": m}))).await.unwrap();
        super::super::parts::delete_part(&db, &actor, b).await.unwrap();
        assert!(db.query("SELECT ID FROM elager_etikett WHERE Tabelle = 'bauteilvariante' AND Ref_ID = ?", &[Value::Int(v2)]).await.unwrap().is_empty());

        assert!(save_label(&db, &actor, "kiste", k, "projekt", LabelInput::default()).await.is_err(), "kind of another owner");
        assert!(save_label(&db, &actor, "bauteil", 1, "inhalt", LabelInput::default()).await.is_err());
        assert!(save_label(&db, &actor, "kiste", 999_999, "inhalt", LabelInput::default()).await.is_err());
        assert!(save_label(&db, &actor, "kiste", k, "fach", input(serde_json::json!({"medium_id": 999_999}))).await.is_err());
        assert!(save_label(&db, &actor, "kiste", k, "fach", input(serde_json::json!({"breite": -3}))).await.is_err());
        assert!(labels(&db, "kiste; DROP TABLE kiste", k).await.is_err());

        let e = super::super::misc::generic_delete(&db, &actor, "elager_medium", m).await.unwrap_err();
        assert!(e.to_string().contains("Etikett"), "{e}");
        delete_label(&db, &actor, "projekt", p, "projekt").await.unwrap();
        assert!(delete_label(&db, &actor, "projekt", p, "projekt").await.is_err());
        super::super::misc::generic_delete(&db, &actor, "kiste", k).await.unwrap();
        assert!(labels(&db, "kiste", k).await.unwrap().is_empty(), "labels go with their box");
        super::super::misc::generic_delete(&db, &actor, "elager_medium", m).await.unwrap();

        // the verdict
        let mut want = Row::new();
        want.insert("bezeichnung".into(), Value::Text("DK-N55224".into()));
        want.insert("serie".into(), Value::Text("QL".into()));
        want.insert("art".into(), Value::Text("endlos".into()));
        want.insert("breite".into(), Value::Float(54.0));
        want.insert("laenge".into(), Value::Null);
        let fuer = " für das Inhaltsetikett von „Sortierbox rot 1“";
        let (ok, msg) = judge(&parse_status(&reply(0x34, 0x37, 54, 0x0a, 0)).unwrap(), &want, Some("QL-720NW"), fuer);
        assert!(ok, "{msg}");
        let (ok, msg) = judge(&parse_status(&reply(0x34, 0x37, 62, 0x0a, 0)).unwrap(), &want, Some("QL-720NW"), fuer);
        assert!(!ok);
        assert_eq!(msg, "Im QL-720NW liegt QL 62 mm endlos, gebraucht wird DK-N55224 (54 mm endlos) für das Inhaltsetikett von „Sortierbox rot 1“");
        let (ok, msg) = judge(&parse_status(&reply(0x34, 0x37, 0, 0x00, 0)).unwrap(), &want, None, "");
        assert!(!ok && msg.contains("kein Medium"), "{msg}");
        let mut b = reply(0x34, 0x37, 54, 0x0a, 0);
        b[9] = 0x10; // cover open
        let (ok, msg) = judge(&parse_status(&b).unwrap(), &want, None, "");
        assert!(!ok && msg.contains("Deckel offen"), "{msg}");
        // PT: 3.5 mm tape is reported as 4 mm
        let mut pt = want.clone();
        pt.insert("serie".into(), Value::Text("PT".into()));
        pt.insert("art".into(), Value::Text("tze".into()));
        pt.insert("breite".into(), Value::Float(3.5));
        assert!(medium_fits(&parse_status(&reply(0x30, 0x68, 4, 0x01, 0)).unwrap(), &pt));
        assert!(!medium_fits(&parse_status(&reply(0x30, 0x68, 6, 0x01, 0)).unwrap(), &pt));
    }

    #[test]
    fn print_request_carries_the_label() {
        let r: PrintRequest = serde_json::from_value(serde_json::json!({"drucker_id": 1, "copies": 2, "etikett": {"art": "fach", "cells": [{"nr": 1, "text": "LED"}]}})).unwrap();
        assert_eq!(r.etikett.layout.art(), "fach");
        assert_eq!(r.copies, Some(2));
        // bitmaps from a client are not taken any more
        assert!(serde_json::from_value::<PrintRequest>(serde_json::json!({"drucker_id": 1, "width": 8, "height": 2, "data": "AAA="})).is_err());
    }

    #[test]
    fn cut_options_are_checked() {
        let req = |v: serde_json::Value| -> PrintRequest {
            let mut o = serde_json::json!({"drucker_id": 1, "etikett": {"art": "kiste", "title": "x"}});
            o.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(o).unwrap()
        };
        let cut = |v, serie, code| cut_of(&req(v), serie, code, "Drucker");
        use raster::Cut;
        assert_eq!(cut(serde_json::json!({}), "QL", 0x37).unwrap(), Cut::default());
        assert_eq!(cut(serde_json::json!({"schnitt": "ende"}), "QL", 0x37).unwrap(), Cut { every: 0, at_end: true, half: false });
        assert_eq!(cut(serde_json::json!({"schnitt": "kein"}), "PT", 0x67).unwrap(), Cut { every: 0, at_end: false, half: false });
        assert_eq!(cut(serde_json::json!({"schnitt": "alle", "schnitt_alle": 5}), "QL", 0x37).unwrap().every, 5);
        assert!(cut(serde_json::json!({"schnitt": "alle"}), "QL", 0x37).is_err());
        assert!(cut(serde_json::json!({"schnitt": "alle", "schnitt_alle": 0}), "QL", 0x37).is_err());
        assert!(cut(serde_json::json!({"schnitt": "manchmal"}), "QL", 0x37).is_err());
        assert!(cut(serde_json::json!({"halbschnitt": true, "schnitt": "ende"}), "QL", 0x37).is_err(), "QL has no half cutter");
        assert!(cut(serde_json::json!({"halbschnitt": true, "schnitt": "ende"}), "PT", 0x67).is_err(), "P700 has no half cutter");
        // half cut needs the auto cut on: the printer half-cuts where it would cut
        assert_eq!(cut(serde_json::json!({"halbschnitt": true}), "PT", 0x68).unwrap(), Cut { every: 1, at_end: true, half: true });
        assert_eq!(cut(serde_json::json!({"halbschnitt": true, "schnitt": "ende"}), "PT", 0x68).unwrap(), Cut { every: 1, at_end: true, half: true });
        assert_eq!(cut(serde_json::json!({"halbschnitt": true, "schnitt": "kein"}), "PT", 0x68).unwrap(), Cut { every: 1, at_end: false, half: true });
        // one strip per job: "every N" would be ignored, so it is refused
        assert!(cut(serde_json::json!({"halbschnitt": true, "schnitt": "alle", "schnitt_alle": 3}), "PT", 0x68).is_err());
    }

    /// The whole catalogue goes into a database, and a medium saved as the
    /// settings send it (whole row, empty texts, numbers as text, an older
    /// endless length 0, a name that is a duplicate already) stays editable.
    #[tokio::test]
    async fn catalogue_imports_and_gui_rows_save() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = super::super::Actor::new("test");
        let r = import_media(&db, &actor, None, false).await.unwrap();
        assert!(r.neu.len() > 100 && r.vorhanden.is_empty(), "{} neu", r.neu.len());
        let all = media(&db).await.unwrap();
        let blau = all.iter().find(|m| m.text("druckfarben").as_deref() == Some("blau")).expect("a tape printing blue");
        let id = blau.int("id").unwrap();
        // an old duplicate of its name, saved before names were checked
        let mut tx = db.begin("t").await.unwrap();
        let name = blau.text("bezeichnung").unwrap();
        let dup = crate::db::crud::insert(&mut tx, "elager_medium", &crate::data! {"bezeichnung" => name.clone(), "serie" => "PT", "laenge" => 0}).await.unwrap();
        tx.commit().await.unwrap();
        for (rid, mut row) in [(id, blau.clone()), (dup, crate::db::crud::get(&db, "elager_medium", dup).await.unwrap().unwrap())] {
            row.insert("info".into(), Value::Text("geändert".into()));
            row.insert("material".into(), Value::Text(String::new()));
            row.insert("breite".into(), Value::Text("12".into()));
            let json = serde_json::to_value(&row).unwrap();
            let r = super::super::misc::generic_save(&db, &actor, "elager_medium", Some(rid), crate::db::crud::data_from_json(&json).unwrap()).await;
            assert!(r.is_ok(), "#{rid}: {r:?}");
        }
        // a new name that is taken is refused
        let r = super::super::misc::generic_save(&db, &actor, "elager_medium", Some(dup), crate::data! {"bezeichnung" => "DK-22205"}).await;
        assert!(r.err().is_some_and(|e| e.to_string().contains("existiert bereits")));
    }

    #[test]
    fn catalogue_parses() {
        let rows = parse_media_csv(CATALOGUE).unwrap();
        let mut seen = std::collections::HashSet::new();
        for r in &rows {
            let b = r.get("bezeichnung").and_then(Value::to_text).unwrap();
            assert!(seen.insert(b.to_lowercase()), "{b} twice in the catalogue");
        }
        // the cardboard roll prints dark by its own setting
        let karton = rows.iter().find(|r| r.get("bezeichnung").and_then(Value::to_text).as_deref() == Some("DK-N55224")).unwrap();
        assert_eq!(karton.get("kraeftig").and_then(Value::as_i64), Some(3));
        let row = |k: Value, material: &str| -> Row {
            let mut r = Row::new();
            r.insert("kraeftig".into(), k);
            r.insert("material".into(), Value::Text(material.into()));
            r
        };
        assert_eq!(dense_print(&row(Value::Null, "Karton")), 3);
        assert_eq!(dense_print(&row(Value::Null, "Papier")), 0);
        assert_eq!(dense_print(&row(Value::Int(0), "Karton")), 0);
        assert_eq!(dense_print(&row(Value::Int(1), "Papier")), 1);
        assert_eq!(dense_print(&row(Value::Int(9), "Papier")), 3);
        let csv = "bezeichnung;serie;breite;laenge;klebend;extra\nDK-11204;ql;17;54;1;x\n# comment\n\nTZe-231;PT;12,0;;ja;\n";
        let rows = parse_media_csv(csv).unwrap();
        assert_eq!(rows.len(), 2);
        let long = format!("bezeichnung;serie\n{};QL\n", "x".repeat(51));
        assert!(parse_media_csv(&long).unwrap_err().to_string().contains("länger als 50"));
        assert_eq!(rows[0].get("serie").and_then(Value::to_text).as_deref(), Some("QL"));
        assert_eq!(rows[1].get("breite").and_then(Value::as_f64), Some(12.0));
        assert!(matches!(rows[1].get("laenge"), Some(Value::Null)));
        assert!(rows[0].get("extra").is_none());
        assert!(parse_media_csv("bezeichnung;breite\nX;3").is_err(), "serie column needed");
        assert!(parse_media_csv("bezeichnung;serie\nX;HP").is_err());
        assert!(parse_media_csv("bezeichnung;serie;breite\nX;QL;breit").is_err());
        assert!(parse_media_csv("bezeichnung;serie\n;QL").is_err());
    }

    #[tokio::test]
    async fn imports_media_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        for st in crate::db::ddl::label_statements(db.backend) {
            // a TRY statement (v5 column on a fresh table) may fail
            let r = db.execute_raw(&st).await;
            assert!(r.is_ok() || st.starts_with(crate::db::ddl::TRY), "{st}: {r:?}");
        }
        db.reload_schema().await.unwrap();
        let actor = super::super::Actor::new("test");
        let csv = "bezeichnung;serie;art;breite;klebend\nDK-N55224;QL;endlos;54;0\nDK-22205;QL;endlos;62;1\n";
        let dry = import_media(&db, &actor, Some(csv), true).await.unwrap();
        assert_eq!(dry.neu.len(), 2);
        assert!(media(&db).await.unwrap().is_empty(), "dry run writes nothing");
        super::super::misc::generic_save(&db, &actor, "elager_medium", None, crate::db::crud::data_from_json(&serde_json::json!({"bezeichnung": "dk-n55224", "serie": "QL"})).unwrap()).await.unwrap();
        let rep = import_media(&db, &actor, Some(csv), false).await.unwrap();
        assert_eq!((rep.neu, rep.vorhanden), (vec!["DK-22205".to_string()], vec!["DK-N55224".to_string()]));
        assert_eq!(media(&db).await.unwrap().len(), 2);
        let again = import_media(&db, &actor, Some(csv), false).await.unwrap();
        assert!(again.neu.is_empty());
        // the list carries the print strength and keeps the catalogue's order
        let csv2 = "bezeichnung;serie;art;breite;kraeftig\nTZe-231;PT;tze;12;\nDK-11209;QL;gestanzt;62;\nKarton;QL;endlos;40;3\n";
        import_media(&db, &actor, Some(csv2), false).await.unwrap();
        let all = media(&db).await.unwrap();
        let names: Vec<String> = all.iter().filter_map(|r| text(r, "bezeichnung")).collect();
        // dk-n55224 was saved without kind and width: last among QL
        assert_eq!(names, ["Karton", "DK-22205", "DK-11209", "dk-n55224", "TZe-231"]);
        assert_eq!(all[0].get("kraeftig").and_then(Value::as_i64), Some(3));
    }

    #[test]
    fn snmp_round_trip() {
        let req = snmp_request(BROTHER_STATUS_OID, 1).unwrap();
        // what snmp.py sends for the same OID
        assert_eq!(&req[..2], &[0x30, req.len() as u8 - 2]);
        assert!(req.windows(6).any(|w| w == b"public"));
        // a response carrying the QL-720NW reply seen on the network
        let status = [
            0x80, 0x20, 0x42, 0x34, 0x37, 0x30, 0, 0, 0, 0, 0x36, 0x0a, 0, 0, 0x1c, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        let int = |x: u8| ber(0x02, &[x]);
        let vb = ber(0x30, &ber(0x30, &[ber_oid(BROTHER_STATUS_OID).unwrap(), ber(0x04, &status)].concat()));
        let resp = ber(0x30, &[int(0), ber(0x04, b"public"), ber(0xa2, &[int(1), int(0), int(0), vb].concat())].concat());
        let s = parse_status(&snmp_value(&resp, 1).unwrap()).unwrap();
        assert!(snmp_value(&resp, 2).is_err(), "answer to another request");
        // long-form length with too many bytes, length past the end
        assert!(ber_read(&[0x04, 0x85, 1, 0, 0, 0, 0], 0).is_err());
        assert!(ber_read(&[0x04, 0x84, 0xff, 0xff, 0xff, 0xff], 0).is_err());
        assert!(is_lp_path("/dev/usb/lp0") && is_lp_path("/dev/usb/lp12"));
        assert!(!is_lp_path("/dev/usb/lp") && !is_lp_path("/dev/usb/lp0/../../sda") && !is_lp_path("/home/x/EleLa.db3"));
        assert!(Conn::open("usb", "/tmp/EleLa.db3").is_err());
        assert_eq!((s.modell.as_str(), s.medium.breite, s.medium.art.as_str()), ("QL-720NW", 54, "endlos"));
        assert_eq!(host_of("192.168.24.174:9100"), "192.168.24.174");
        assert_eq!(host_of("[fe80::1]:9100"), "fe80::1");
        assert_eq!(host_of("drucker"), "drucker");
        assert!(has_port("drucker:9100") && has_port("[fe80::1]:9100"));
        assert!(!has_port("drucker") && !has_port("fe80::1") && !has_port("[fe80::1]"));
    }

    #[test]
    fn series_from_names() {
        assert_eq!(series_of("QL-820NWB"), Some("QL"));
        assert_eq!(series_of("Brother PT-P750W"), Some("PT"));
        assert_eq!(series_of("HP LaserJet"), None);
    }

    #[test]
    fn status_request_ends_with_esc_i_s() {
        let r = status_request();
        assert_eq!(r.len(), 205);
        assert_eq!(&r[200..], &[0x1b, 0x40, 0x1b, 0x69, 0x53]);
    }

    #[test]
    fn matches_media_by_series_and_size() {
        use crate::db::Value as V;
        let row = |id: i64, s: &str, b: f64, l: Option<f64>| {
            let mut r = Row::new();
            r.insert("id".into(), V::Int(id));
            r.insert("serie".into(), V::Text(s.into()));
            r.insert("breite".into(), V::Float(b));
            r.insert("laenge".into(), l.map(V::Float).unwrap_or(V::Null));
            r
        };
        let media = vec![row(1, "QL", 62.0, None), row(2, "QL", 17.0, Some(54.0)), row(3, "PT", 12.0, None), row(4, "QL", 62.0, Some(29.0))];
        let s = parse_status(&reply(0x34, 0x41, 62, 0x0a, 0)).unwrap();
        let ids: Vec<i64> = matching_media(&s, &media).iter().map(|r| r.get("id").unwrap().as_i64().unwrap()).collect();
        assert_eq!(ids, vec![1]);
        let s = parse_status(&reply(0x30, 0x68, 12, 0x01, 0)).unwrap();
        let ids: Vec<i64> = matching_media(&s, &media).iter().map(|r| r.get("id").unwrap().as_i64().unwrap()).collect();
        assert_eq!(ids, vec![3]);
    }
}
