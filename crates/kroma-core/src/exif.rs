//! Pure-Rust EXIF & Image Metadata Parser, Inspector & Lossless Binary Patcher!
//!
//! - Parses Little-Endian (`II`) and Big-Endian (`MM`) TIFF/EXIF structures safely with full bounds checking:
//!   - IFD0: Make, Model, Orientation, Software, DateTime, Artist, Copyright, ImageDescription
//!   - Exif Sub-IFD: LensModel, ExposureTime, FNumber, ISO, FocalLength, 35mm Equiv, ExposureBias,
//!     DateTimeOriginal, Flash, WhiteBalance, MeteringMode, ColorSpace
//!   - GPS Sub-IFD: Latitude / Longitude (with 1-click privacy scrub!)
//! - Losslessly preserves ALL original camera tags & Makernotes on export by relocating only IFD0
//!   when patching Artist/Copyright/Description/Software, resetting `Orientation = 1`, updating
//!   `PixelXDimension`/`PixelYDimension`, and optionally scrubbing all GPS coordinates!

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageMetadata {
    /// Raw TIFF-formatted EXIF bytes (starting with `II\x2A\x00` or `MM\x00\x2A`, without `Exif\0\0`).
    #[serde(skip)]
    pub raw_exif: Option<Vec<u8>>,
    /// Raw embedded ICC color profile bytes (preserved across open -> .kra -> export!).
    #[serde(skip)]
    pub icc_profile: Option<Vec<u8>>,
    /// Editable photographer / artist override (EXIF tag `0x013B`).
    #[serde(default)]
    pub artist: Option<String>,
    /// Editable copyright notice override (EXIF tag `0x8298`).
    #[serde(default)]
    pub copyright: Option<String>,
    /// Editable image description / caption override (EXIF tag `0x010E`).
    #[serde(default)]
    pub description: Option<String>,
    /// Editable software tag (EXIF tag `0x0131`, defaults to `"Kroma Studio"` on export).
    #[serde(default)]
    pub software: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ExifSummary {
    pub make: String,
    pub model: String,
    pub lens_model: String,
    pub date_taken: String,
    pub exposure_time: String,
    pub f_number: String,
    pub iso: String,
    pub focal_length: String,
    pub focal_length_35mm: String,
    pub exposure_bias: String,
    pub flash: String,
    pub white_balance: String,
    pub metering_mode: String,
    pub color_space: String,
    pub orientation: u16,
    pub artist: String,
    pub copyright: String,
    pub description: String,
    pub software: String,
    pub has_gps: bool,
    pub gps_coords: String,
}

impl ExifSummary {
    pub fn camera_display(&self) -> String {
        let mk = self.make.trim();
        let md = self.model.trim();
        if mk.is_empty() {
            md.to_string()
        } else if md.is_empty() {
            mk.to_string()
        } else if md.to_ascii_lowercase().starts_with(&mk.to_ascii_lowercase()) {
            md.to_string()
        } else {
            format!("{mk} {md}")
        }
    }

    pub fn exposure_line(&self) -> String {
        let mut parts = Vec::new();
        if !self.focal_length.is_empty() {
            parts.push(self.focal_length.clone());
        }
        if !self.f_number.is_empty() {
            parts.push(self.f_number.clone());
        }
        if !self.exposure_time.is_empty() {
            parts.push(self.exposure_time.clone());
        }
        if !self.iso.is_empty() {
            parts.push(self.iso.clone());
        }
        parts.join(" · ")
    }
}

/// Strip optional `Exif\0\0` 6-byte JPEG APP1 header so we always hold pure TIFF bytes (`II` or `MM`).
pub fn normalize_raw_exif(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    if bytes.starts_with(b"Exif\0\0") {
        bytes.drain(0..6);
    }
    if bytes.len() >= 8
        && ((bytes[0] == b'I' && bytes[1] == b'I') || (bytes[0] == b'M' && bytes[1] == b'M'))
    {
        Some(bytes)
    } else {
        None
    }
}

impl ImageMetadata {
    pub fn from_raw(raw_exif: Option<Vec<u8>>, icc_profile: Option<Vec<u8>>) -> Self {
        let raw_exif = raw_exif.and_then(normalize_raw_exif);
        let parsed = raw_exif.as_deref().map(parse_exif_summary).unwrap_or_default();
        let non_empty = |s: String| {
            let t = s.trim().to_string();
            if t.is_empty() { None } else { Some(t) }
        };
        Self {
            raw_exif,
            icc_profile: icc_profile.filter(|v| !v.is_empty()),
            artist: non_empty(parsed.artist),
            copyright: non_empty(parsed.copyright),
            description: non_empty(parsed.description),
            software: non_empty(parsed.software),
        }
    }

    pub fn has_exif_or_text(&self) -> bool {
        self.raw_exif.is_some()
            || self.artist.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.copyright.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.description.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    pub fn has_gps(&self) -> bool {
        self.raw_exif
            .as_deref()
            .is_some_and(|b| parse_exif_summary(b).has_gps)
    }

    pub fn summary(&self) -> ExifSummary {
        let mut s = self
            .raw_exif
            .as_deref()
            .map(parse_exif_summary)
            .unwrap_or_default();
        if let Some(ref a) = self.artist {
            s.artist = a.clone();
        }
        if let Some(ref c) = self.copyright {
            s.copyright = c.clone();
        }
        if let Some(ref d) = self.description {
            s.description = d.clone();
        }
        if let Some(ref sw) = self.software {
            s.software = sw.clone();
        }
        s
    }

    pub fn short_camera_badge(&self) -> Option<String> {
        let s = self.summary();
        let cam = s.camera_display();
        let exp = s.exposure_line();
        match (cam.is_empty(), exp.is_empty()) {
            (true, true) => None,
            (false, true) => Some(cam),
            (true, false) => Some(exp),
            (false, false) => Some(format!("{cam} · {exp}")),
        }
    }

    /// Permanently scrubs GPS coordinates & GPS IFD pointer from `raw_exif` in-place!
    pub fn strip_gps_now(&mut self) -> bool {
        if let Some(raw) = self.raw_exif.take() {
            let had_gps = parse_exif_summary(&raw).has_gps;
            let cleaned = patch_tiff_exif(&raw, None, None, true, None, None, None, None);
            self.raw_exif = Some(cleaned);
            had_gps
        } else {
            false
        }
    }

    pub fn clear_all_exif(&mut self) {
        self.raw_exif = None;
        self.artist = None;
        self.copyright = None;
        self.description = None;
        self.software = None;
    }

    /// Builds a clean, spec-compliant raw TIFF EXIF payload ready for JPEG / PNG / WebP export!
    /// - Preserves all original camera/lens/exposure tags when `raw_exif` is present
    /// - Resets `Orientation` to `1` (Normal) so viewers never double-rotate
    /// - Updates `PixelXDimension` / `PixelYDimension` to match exported dimensions
    /// - Optionally scrubs GPS coordinates cleanly (`strip_gps = true`)
    /// - Writes user Artist / Copyright / Description / Software tags cleanly!
    pub fn build_export_exif(&self, width: u32, height: u32, strip_gps: bool) -> Option<Vec<u8>> {
        let sw_str = self
            .software
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Kroma Studio");

        if let Some(ref raw) = self.raw_exif {
            let patched = patch_tiff_exif(
                raw,
                Some(width),
                Some(height),
                strip_gps,
                self.artist.as_deref(),
                self.copyright.as_deref(),
                self.description.as_deref(),
                Some(sw_str),
            );
            // JPEG APP1 segment max payload is 65533 bytes (minus 6-byte "Exif\0\0" = 65527).
            // If a camera had huge Makernotes + relocated IFD0 that barely exceeded 65500, fall back cleanly!
            if patched.len() <= 65_500 {
                return Some(patched);
            }
            return Some(build_minimal_exif(
                width,
                height,
                self.artist.as_deref(),
                self.copyright.as_deref(),
                self.description.as_deref(),
                sw_str,
            ));
        }

        if self.has_exif_or_text() {
            return Some(build_minimal_exif(
                width,
                height,
                self.artist.as_deref(),
                self.copyright.as_deref(),
                self.description.as_deref(),
                sw_str,
            ));
        }
        None
    }
}

// =============================================================================
// Low-Level Safe TIFF / EXIF Reader
// =============================================================================

#[derive(Clone, Copy)]
struct TiffReader<'a> {
    buf: &'a [u8],
    le: bool,
}

impl<'a> TiffReader<'a> {
    fn new(raw: &'a [u8]) -> Option<Self> {
        let buf = if raw.starts_with(b"Exif\0\0") { &raw[6..] } else { raw };
        if buf.len() < 8 {
            return None;
        }
        let le = match (buf[0], buf[1]) {
            (b'I', b'I') => true,
            (b'M', b'M') => false,
            _ => return None,
        };
        let r = Self { buf, le };
        if r.u16(2)? != 42 {
            return None;
        }
        Some(r)
    }

    fn u16(&self, off: usize) -> Option<u16> {
        let s = self.buf.get(off..off + 2)?;
        Some(if self.le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    }

    fn u32(&self, off: usize) -> Option<u32> {
        let s = self.buf.get(off..off + 4)?;
        Some(if self.le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    }

    fn i32(&self, off: usize) -> Option<i32> {
        let s = self.buf.get(off..off + 4)?;
        Some(if self.le {
            i32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            i32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    }

    fn ifd_entries(&self, ifd_off: usize) -> Vec<IfdEntry> {
        let mut out = Vec::new();
        let Some(count) = self.u16(ifd_off) else { return out };
        let count = (count as usize).min(256);
        for i in 0..count {
            let e_off = ifd_off + 2 + i * 12;
            let (Some(tag), Some(typ), Some(cnt), Some(val_off)) = (
                self.u16(e_off),
                self.u16(e_off + 2),
                self.u32(e_off + 4),
                self.u32(e_off + 8),
            ) else {
                break;
            };
            out.push(IfdEntry {
                entry_off: e_off,
                tag,
                typ,
                count: cnt,
                val_or_off: val_off,
            });
        }
        out
    }

    fn entry_bytes(&self, e: &IfdEntry) -> Option<&'a [u8]> {
        let elem_sz = type_size(e.typ)?;
        let total = (e.count as usize).checked_mul(elem_sz)?;
        if total == 0 || total > 65_536 {
            return None;
        }
        if total <= 4 {
            self.buf.get(e.entry_off + 8..e.entry_off + 8 + total)
        } else {
            let off = e.val_or_off as usize;
            self.buf.get(off..off + total)
        }
    }

    fn read_ascii(&self, e: &IfdEntry) -> Option<String> {
        let b = self.entry_bytes(e)?;
        let trimmed = b.split(|&c| c == 0).next().unwrap_or(b);
        let s = String::from_utf8_lossy(trimmed).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    fn read_u16_first(&self, e: &IfdEntry) -> Option<u16> {
        let b = self.entry_bytes(e)?;
        if e.typ == 3 && b.len() >= 2 {
            Some(if self.le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
        } else if e.typ == 4 && b.len() >= 4 {
            let v = if self.le {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            } else {
                u32::from_be_bytes([b[0], b[1], b[2], b[3]])
            };
            Some(v.min(u16::MAX as u32) as u16)
        } else {
            None
        }
    }

    fn read_u32_first(&self, e: &IfdEntry) -> Option<u32> {
        let b = self.entry_bytes(e)?;
        if e.typ == 4 && b.len() >= 4 {
            Some(if self.le {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            } else {
                u32::from_be_bytes([b[0], b[1], b[2], b[3]])
            })
        } else if e.typ == 3 && b.len() >= 2 {
            Some(self.read_u16_first(e)? as u32)
        } else {
            None
        }
    }

    fn read_urational(&self, e: &IfdEntry, idx: usize) -> Option<(u32, u32)> {
        if e.typ != 5 || (idx as u32) >= e.count {
            return None;
        }
        let off = e.val_or_off as usize + idx * 8;
        Some((self.u32(off)?, self.u32(off + 4)?))
    }

    fn read_srational(&self, e: &IfdEntry, idx: usize) -> Option<(i32, i32)> {
        if e.typ != 10 || (idx as u32) >= e.count {
            return None;
        }
        let off = e.val_or_off as usize + idx * 8;
        Some((self.i32(off)?, self.i32(off + 4)?))
    }
}

#[derive(Clone, Copy, Debug)]
struct IfdEntry {
    entry_off: usize,
    tag: u16,
    typ: u16,
    count: u32,
    val_or_off: u32,
}

fn type_size(typ: u16) -> Option<usize> {
    match typ {
        1 | 2 | 6 | 7 => Some(1), // BYTE, ASCII, SBYTE, UNDEFINED
        3 | 8 => Some(2),         // SHORT, SSHORT
        4 | 9 | 11 => Some(4),    // LONG, SLONG, FLOAT
        5 | 10 | 12 => Some(8),   // RATIONAL, SRATIONAL, DOUBLE
        _ => None,
    }
}

pub fn parse_exif_summary(raw: &[u8]) -> ExifSummary {
    let mut sum = ExifSummary { orientation: 1, ..Default::default() };
    let Some(r) = TiffReader::new(raw) else {
        return sum;
    };
    let Some(ifd0_off) = r.u32(4).map(|v| v as usize) else {
        return sum;
    };

    let mut exif_ifd_off: Option<usize> = None;
    let mut gps_ifd_off: Option<usize> = None;

    for e in r.ifd_entries(ifd0_off) {
        match e.tag {
            0x010E => if let Some(s) = r.read_ascii(&e) { sum.description = s; },
            0x010F => if let Some(s) = r.read_ascii(&e) { sum.make = s; },
            0x0110 => if let Some(s) = r.read_ascii(&e) { sum.model = s; },
            0x0112 => if let Some(v) = r.read_u16_first(&e) { sum.orientation = v; },
            0x0131 => if let Some(s) = r.read_ascii(&e) { sum.software = s; },
            0x0132 => if sum.date_taken.is_empty() {
                if let Some(s) = r.read_ascii(&e) { sum.date_taken = s; }
            },
            0x013B => if let Some(s) = r.read_ascii(&e) { sum.artist = s; },
            0x8298 => if let Some(s) = r.read_ascii(&e) { sum.copyright = s; },
            0x8769 => exif_ifd_off = r.read_u32_first(&e).map(|v| v as usize),
            0x8825 => gps_ifd_off = r.read_u32_first(&e).map(|v| v as usize),
            _ => {}
        }
    }

    if let Some(ex_off) = exif_ifd_off {
        for e in r.ifd_entries(ex_off) {
            match e.tag {
                0x829A => {
                    if let Some((num, den)) = r.read_urational(&e, 0) {
                        if den > 0 && num > 0 {
                            let secs = num as f64 / den as f64;
                            sum.exposure_time = if secs >= 0.5 {
                                if (secs - secs.round()).abs() < 0.05 {
                                    format!("{}s", secs.round() as u32)
                                } else {
                                    format!("{secs:.1}s")
                                }
                            } else {
                                let inv = (den as f64 / num as f64).round().max(1.0) as u32;
                                format!("1/{inv}s")
                            };
                        }
                    }
                }
                0x829D => {
                    if let Some((num, den)) = r.read_urational(&e, 0) {
                        if den > 0 && num > 0 {
                            let f = num as f64 / den as f64;
                            sum.f_number = if (f - f.round()).abs() < 0.05 {
                                format!("f/{:.0}", f.round())
                            } else {
                                format!("f/{f:.1}")
                            };
                        }
                    }
                }
                0x8827 => {
                    if let Some(v) = r.read_u32_first(&e) {
                        sum.iso = format!("ISO {v}");
                    }
                }
                0x9003 => if let Some(s) = r.read_ascii(&e) { sum.date_taken = s; },
                0x9204 => {
                    if let Some((num, den)) = r.read_srational(&e, 0) {
                        if den != 0 {
                            let ev = num as f64 / den as f64;
                            sum.exposure_bias = if ev.abs() < 0.01 {
                                "0.0 EV".into()
                            } else {
                                format!("{ev:+.1} EV")
                            };
                        }
                    }
                }
                0x9207 => {
                    if let Some(m) = r.read_u16_first(&e) {
                        sum.metering_mode = match m {
                            1 => "Average",
                            2 => "Center-Weighted",
                            3 => "Spot",
                            4 => "Multi-Spot",
                            5 => "Pattern / Matrix",
                            6 => "Partial",
                            _ => "Other",
                        }
                        .into();
                    }
                }
                0x9209 => {
                    if let Some(fl) = r.read_u16_first(&e) {
                        sum.flash = if (fl & 1) != 0 { "Fired" } else { "Did not fire" }.into();
                    }
                }
                0x920A => {
                    if let Some((num, den)) = r.read_urational(&e, 0) {
                        if den > 0 && num > 0 {
                            let mm = num as f64 / den as f64;
                            sum.focal_length = if (mm - mm.round()).abs() < 0.05 {
                                format!("{}mm", mm.round() as u32)
                            } else {
                                format!("{mm:.1}mm")
                            };
                        }
                    }
                }
                0xA001 => {
                    if let Some(cs) = r.read_u16_first(&e) {
                        sum.color_space = match cs {
                            1 => "sRGB".into(),
                            2 => "Adobe RGB".into(),
                            0xFFFF => "Uncalibrated / Wide Gamut".into(),
                            other => format!("Code {other}"),
                        };
                    }
                }
                0xA403 => {
                    if let Some(wb) = r.read_u16_first(&e) {
                        sum.white_balance = match wb {
                            0 => "Auto",
                            1 => "Manual",
                            _ => "Other",
                        }
                        .into();
                    }
                }
                0xA405 => {
                    if let Some(mm35) = r.read_u16_first(&e) {
                        if mm35 > 0 {
                            sum.focal_length_35mm = format!("{mm35}mm (35mm eq.)");
                        }
                    }
                }
                0xA434 => if let Some(s) = r.read_ascii(&e) { sum.lens_model = s; },
                _ => {}
            }
        }
    }

    if let Some(g_off) = gps_ifd_off {
        let gps_entries = r.ifd_entries(g_off);
        let mut lat_ref = String::new();
        let mut lon_ref = String::new();
        let mut lat_deg: Option<f64> = None;
        let mut lon_deg: Option<f64> = None;
        for e in &gps_entries {
            match e.tag {
                1 => if let Some(s) = r.read_ascii(e) { lat_ref = s; },
                2 => {
                    if let (Some((d1, d2)), Some((m1, m2)), Some((s1, s2))) = (
                        r.read_urational(e, 0),
                        r.read_urational(e, 1),
                        r.read_urational(e, 2),
                    ) {
                        if d2 > 0 && m2 > 0 && s2 > 0 {
                            lat_deg = Some(d1 as f64 / d2 as f64 + (m1 as f64 / m2 as f64) / 60.0 + (s1 as f64 / s2 as f64) / 3600.0);
                        }
                    }
                }
                3 => if let Some(s) = r.read_ascii(e) { lon_ref = s; },
                4 => {
                    if let (Some((d1, d2)), Some((m1, m2)), Some((s1, s2))) = (
                        r.read_urational(e, 0),
                        r.read_urational(e, 1),
                        r.read_urational(e, 2),
                    ) {
                        if d2 > 0 && m2 > 0 && s2 > 0 {
                            lon_deg = Some(d1 as f64 / d2 as f64 + (m1 as f64 / m2 as f64) / 60.0 + (s1 as f64 / s2 as f64) / 3600.0);
                        }
                    }
                }
                _ => {}
            }
        }
        if let (Some(lat), Some(lon)) = (lat_deg, lon_deg) {
            sum.has_gps = true;
            let lr = if lat_ref.is_empty() { "N" } else { lat_ref.as_str() };
            let nr = if lon_ref.is_empty() { "E" } else { lon_ref.as_str() };
            sum.gps_coords = format!("{lat:.5}° {lr}, {lon:.5}° {nr}");
        } else if !gps_entries.is_empty() {
            sum.has_gps = true;
            sum.gps_coords = "GPS Metadata Present".into();
        }
    }

    sum
}

// =============================================================================
// Lossless TIFF / EXIF Patcher & Builder (Preserves All Camera Tags + Makernotes!)
// =============================================================================

fn write_u16(buf: &mut [u8], off: usize, v: u16, le: bool) {
    if let Some(dst) = buf.get_mut(off..off + 2) {
        dst.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
    }
}

fn write_u32(buf: &mut [u8], off: usize, v: u32, le: bool) {
    if let Some(dst) = buf.get_mut(off..off + 4) {
        dst.copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
    }
}

fn push_u16(buf: &mut Vec<u8>, v: u16, le: bool) {
    buf.extend_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
}

fn push_u32(buf: &mut Vec<u8>, v: u32, le: bool) {
    buf.extend_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
}

#[allow(clippy::too_many_arguments)]
fn patch_tiff_exif(
    raw: &[u8],
    new_width: Option<u32>,
    new_height: Option<u32>,
    strip_gps: bool,
    artist: Option<&str>,
    copyright: Option<&str>,
    description: Option<&str>,
    software: Option<&str>,
) -> Vec<u8> {
    let Some(reader) = TiffReader::new(raw) else {
        return raw.to_vec();
    };
    let le = reader.le;
    let mut out = reader.buf.to_vec();
    let Some(ifd0_off) = reader.u32(4).map(|v| v as usize) else {
        return out;
    };
    let entries = reader.ifd_entries(ifd0_off);
    if entries.is_empty() {
        return out;
    }

    // Read next-IFD pointer (e.g. IFD1 thumbnail) at end of IFD0
    let next_ifd_off_pos = ifd0_off + 2 + entries.len() * 12;
    let next_ifd_ptr = reader.u32(next_ifd_off_pos).unwrap_or(0);

    // 1. Update Exif Sub-IFD PixelXDimension / PixelYDimension in-place if present
    let exif_ifd_off = entries
        .iter()
        .find(|e| e.tag == 0x8769)
        .and_then(|e| reader.read_u32_first(e))
        .map(|v| v as usize);
    if let (Some(ex_off), Some(w), Some(h)) = (exif_ifd_off, new_width, new_height) {
        for e in reader.ifd_entries(ex_off) {
            if e.tag == 0xA002 {
                if e.typ == 4 {
                    write_u32(&mut out, e.entry_off + 8, w, le);
                } else if e.typ == 3 && w <= u16::MAX as u32 {
                    write_u16(&mut out, e.entry_off + 8, w as u16, le);
                }
            } else if e.tag == 0xA003 {
                if e.typ == 4 {
                    write_u32(&mut out, e.entry_off + 8, h, le);
                } else if e.typ == 3 && h <= u16::MAX as u32 {
                    write_u16(&mut out, e.entry_off + 8, h as u16, le);
                }
            }
        }
    }

    // 2. If `strip_gps`, zero out the GPS IFD entries & its rational payloads for complete privacy!
    if strip_gps {
        if let Some(g_off) = entries
            .iter()
            .find(|e| e.tag == 0x8825)
            .and_then(|e| reader.read_u32_first(e))
            .map(|v| v as usize)
        {
            let gps_entries = reader.ifd_entries(g_off);
            for ge in &gps_entries {
                if let Some(sz) = type_size(ge.typ) {
                    if let Some(total) = (ge.count as usize).checked_mul(sz) {
                        if total > 4 && total <= 4096 {
                            let off = ge.val_or_off as usize;
                            if let Some(slice) = out.get_mut(off..off + total) {
                                slice.fill(0);
                            }
                        }
                    }
                }
            }
            let gps_table_bytes = 2 + gps_entries.len() * 12 + 4;
            if let Some(slice) = out.get_mut(g_off..g_off + gps_table_bytes) {
                slice.fill(0);
            }
        }
    }

    // 3. Build a clean relocated IFD0 at the end of `out` so EVERY original offset remains 100% valid!
    // Pad to 2-byte alignment
    if out.len() % 2 != 0 {
        out.push(0);
    }

    struct RawIfdSlot {
        tag: u16,
        typ: u16,
        count: u32,
        inline_bytes: [u8; 4],
    }

    let make_ascii_slot = |tag: u16, text: &str, buf: &mut Vec<u8>| -> RawIfdSlot {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let count = bytes.len() as u32;
        let mut inline_bytes = [0u8; 4];
        if bytes.len() <= 4 {
            inline_bytes[..bytes.len()].copy_from_slice(&bytes);
        } else {
            if buf.len() % 2 != 0 {
                buf.push(0);
            }
            let off = buf.len() as u32;
            buf.extend_from_slice(&bytes);
            inline_bytes = if le { off.to_le_bytes() } else { off.to_be_bytes() };
        }
        RawIfdSlot { tag, typ: 2, count, inline_bytes }
    };

    let mut new_slots: Vec<RawIfdSlot> = Vec::with_capacity(entries.len() + 5);
    let mut has_orientation = false;

    for e in &entries {
        if strip_gps && e.tag == 0x8825 {
            continue; // Remove GPS IFD pointer!
        }
        if matches!(e.tag, 0x010E | 0x0131 | 0x013B | 0x8298) {
            // Will be replaced cleanly below if present
            continue;
        }
        let mut raw_val = [0u8; 4];
        if let Some(s) = reader.buf.get(e.entry_off + 8..e.entry_off + 12) {
            raw_val.copy_from_slice(s);
        }
        if e.tag == 0x0112 {
            // Reset Orientation to 1 (Normal — Kroma already physically oriented the pixels!)
            has_orientation = true;
            let mut b = [0u8; 4];
            let one = if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
            b[0] = one[0];
            b[1] = one[1];
            new_slots.push(RawIfdSlot { tag: 0x0112, typ: 3, count: 1, inline_bytes: b });
        } else {
            new_slots.push(RawIfdSlot { tag: e.tag, typ: e.typ, count: e.count, inline_bytes: raw_val });
        }
    }

    if !has_orientation {
        let mut b = [0u8; 4];
        let one = if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
        b[0] = one[0];
        b[1] = one[1];
        new_slots.push(RawIfdSlot { tag: 0x0112, typ: 3, count: 1, inline_bytes: b });
    }

    if let Some(desc) = description.map(str::trim).filter(|s| !s.is_empty()) {
        new_slots.push(make_ascii_slot(0x010E, desc, &mut out));
    }
    if let Some(sw) = software.map(str::trim).filter(|s| !s.is_empty()) {
        new_slots.push(make_ascii_slot(0x0131, sw, &mut out));
    }
    if let Some(art) = artist.map(str::trim).filter(|s| !s.is_empty()) {
        new_slots.push(make_ascii_slot(0x013B, art, &mut out));
    }
    if let Some(cp) = copyright.map(str::trim).filter(|s| !s.is_empty()) {
        new_slots.push(make_ascii_slot(0x8298, cp, &mut out));
    }

    // TIFF spec requires IFD entries sorted in ascending tag order!
    new_slots.sort_by_key(|s| s.tag);

    if out.len() % 2 != 0 {
        out.push(0);
    }
    let new_ifd0_off = out.len() as u32;
    push_u16(&mut out, new_slots.len() as u16, le);
    for s in &new_slots {
        push_u16(&mut out, s.tag, le);
        push_u16(&mut out, s.typ, le);
        push_u32(&mut out, s.count, le);
        out.extend_from_slice(&s.inline_bytes);
    }
    push_u32(&mut out, next_ifd_ptr, le);

    // Point TIFF header bytes 4..8 at our clean relocated IFD0!
    write_u32(&mut out, 4, new_ifd0_off, le);
    out
}

/// Builds a fresh, minimal, 100% spec-compliant Little-Endian TIFF EXIF block from scratch!
pub fn build_minimal_exif(
    width: u32,
    height: u32,
    artist: Option<&str>,
    copyright: Option<&str>,
    description: Option<&str>,
    software: &str,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    // TIFF Little-Endian Header: "II", 42, IFD0 offset = 8
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());

    let mut ascii_fields: Vec<(u16, Vec<u8>)> = Vec::new();
    if let Some(d) = description.map(str::trim).filter(|s| !s.is_empty()) {
        let mut b = d.as_bytes().to_vec();
        b.push(0);
        ascii_fields.push((0x010E, b));
    }
    if !software.trim().is_empty() {
        let mut b = software.trim().as_bytes().to_vec();
        b.push(0);
        ascii_fields.push((0x0131, b));
    }
    if let Some(a) = artist.map(str::trim).filter(|s| !s.is_empty()) {
        let mut b = a.as_bytes().to_vec();
        b.push(0);
        ascii_fields.push((0x013B, b));
    }
    if let Some(c) = copyright.map(str::trim).filter(|s| !s.is_empty()) {
        let mut b = c.as_bytes().to_vec();
        b.push(0);
        ascii_fields.push((0x8298, b));
    }

    // IFD0 entries: ImageWidth (0x0100), ImageLength (0x0101), Orientation (0x0112), + ascii_fields
    let mut tags: Vec<(u16, u16, u32, [u8; 4])> = Vec::new();
    tags.push((0x0100, 4, 1, width.to_le_bytes()));
    tags.push((0x0101, 4, 1, height.to_le_bytes()));
    tags.push((0x0112, 3, 1, [1, 0, 0, 0]));

    let total_entries = tags.len() + ascii_fields.len();
    let mut data_off = 8 + 2 + total_entries * 12 + 4;
    let mut trailing_data = Vec::new();

    for (tag, bytes) in ascii_fields {
        let cnt = bytes.len() as u32;
        if bytes.len() <= 4 {
            let mut inline = [0u8; 4];
            inline[..bytes.len()].copy_from_slice(&bytes);
            tags.push((tag, 2, cnt, inline));
        } else {
            tags.push((tag, 2, cnt, (data_off as u32).to_le_bytes()));
            trailing_data.extend_from_slice(&bytes);
            data_off += bytes.len();
            if trailing_data.len() % 2 != 0 {
                trailing_data.push(0);
                data_off += 1;
            }
        }
    }

    tags.sort_by_key(|t| t.0);
    out.extend_from_slice(&(tags.len() as u16).to_le_bytes());
    for (tag, typ, cnt, val) in tags {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&cnt.to_le_bytes());
        out.extend_from_slice(&val);
    }
    out.extend_from_slice(&0u32.to_le_bytes()); // Next IFD = 0
    out.extend_from_slice(&trailing_data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_build_parse_patch_and_gps_strip_work() {
        // 1. Build a rich synthetic Little-Endian TIFF EXIF containing Camera, Exposure, Orientation=6, AND GPS!
        let mut raw = Vec::new();
        raw.extend_from_slice(b"II");
        raw.extend_from_slice(&42u16.to_le_bytes());
        raw.extend_from_slice(&8u32.to_le_bytes());

        // IFD0 at offset 8: 5 entries -> Make, Model, Orientation=6, ExifIFD, GPSIFD
        let ifd0_entries = 5u16;
        let data_start = 8 + 2 + (ifd0_entries as usize) * 12 + 4; // 74
        let make = b"SONY\0"; // 5 bytes at 74
        let model = b"ILCE-7M4\0"; // 9 bytes at 80
        let exif_ifd_off = 90usize; // 3 entries -> 2 + 36 + 4 = 42 bytes -> ends 132
        let exp_rat_off = 132usize; // 8 bytes -> ends 140
        let fnum_rat_off = 140usize; // 8 bytes -> ends 148
        let gps_ifd_off = 148usize; // 4 entries -> 2 + 48 + 4 = 54 bytes -> ends 202
        let lat_off = 202usize; // 24 bytes -> ends 226
        let lon_off = 226usize; // 24 bytes -> ends 250

        raw.extend_from_slice(&ifd0_entries.to_le_bytes());
        // Make (0x010F)
        raw.extend_from_slice(&0x010Fu16.to_le_bytes());
        raw.extend_from_slice(&2u16.to_le_bytes());
        raw.extend_from_slice(&(make.len() as u32).to_le_bytes());
        raw.extend_from_slice(&(data_start as u32).to_le_bytes());
        // Model (0x0110)
        raw.extend_from_slice(&0x0110u16.to_le_bytes());
        raw.extend_from_slice(&2u16.to_le_bytes());
        raw.extend_from_slice(&(model.len() as u32).to_le_bytes());
        raw.extend_from_slice(&80u32.to_le_bytes());
        // Orientation (0x0112) = 6 (Rotate 90 CW)
        raw.extend_from_slice(&0x0112u16.to_le_bytes());
        raw.extend_from_slice(&3u16.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&[6, 0, 0, 0]);
        // ExifIFDPointer (0x8769)
        raw.extend_from_slice(&0x8769u16.to_le_bytes());
        raw.extend_from_slice(&4u16.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&(exif_ifd_off as u32).to_le_bytes());
        // GPSIFDPointer (0x8825)
        raw.extend_from_slice(&0x8825u16.to_le_bytes());
        raw.extend_from_slice(&4u16.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&(gps_ifd_off as u32).to_le_bytes());
        // Next IFD = 0
        raw.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(raw.len(), data_start);
        raw.extend_from_slice(make);
        raw.push(0); // pad to 80
        raw.extend_from_slice(model);
        raw.push(0); // pad to 90

        assert_eq!(raw.len(), exif_ifd_off);
        raw.extend_from_slice(&3u16.to_le_bytes());
        // ExposureTime = 1/250
        raw.extend_from_slice(&0x829Au16.to_le_bytes());
        raw.extend_from_slice(&5u16.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&(exp_rat_off as u32).to_le_bytes());
        // FNumber = 28/10 (f/2.8)
        raw.extend_from_slice(&0x829Du16.to_le_bytes());
        raw.extend_from_slice(&5u16.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&(fnum_rat_off as u32).to_le_bytes());
        // ISO = 400
        raw.extend_from_slice(&0x8827u16.to_le_bytes());
        raw.extend_from_slice(&3u16.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&[0x90, 0x01, 0, 0]);
        raw.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(raw.len(), exp_rat_off);
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&250u32.to_le_bytes());
        assert_eq!(raw.len(), fnum_rat_off);
        raw.extend_from_slice(&28u32.to_le_bytes());
        raw.extend_from_slice(&10u32.to_le_bytes());

        assert_eq!(raw.len(), gps_ifd_off);
        raw.extend_from_slice(&4u16.to_le_bytes());
        raw.extend_from_slice(&1u16.to_le_bytes());
        raw.extend_from_slice(&2u16.to_le_bytes());
        raw.extend_from_slice(&2u32.to_le_bytes());
        raw.extend_from_slice(b"N\0\0\0");
        raw.extend_from_slice(&2u16.to_le_bytes());
        raw.extend_from_slice(&5u16.to_le_bytes());
        raw.extend_from_slice(&3u32.to_le_bytes());
        raw.extend_from_slice(&(lat_off as u32).to_le_bytes());
        raw.extend_from_slice(&3u16.to_le_bytes());
        raw.extend_from_slice(&2u16.to_le_bytes());
        raw.extend_from_slice(&2u32.to_le_bytes());
        raw.extend_from_slice(b"E\0\0\0");
        raw.extend_from_slice(&4u16.to_le_bytes());
        raw.extend_from_slice(&5u16.to_le_bytes());
        raw.extend_from_slice(&3u32.to_le_bytes());
        raw.extend_from_slice(&(lon_off as u32).to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(raw.len(), lat_off);
        for (n, d) in [(54u32, 1u32), (41, 1), (14, 1)] {
            raw.extend_from_slice(&n.to_le_bytes());
            raw.extend_from_slice(&d.to_le_bytes());
        }
        assert_eq!(raw.len(), lon_off);
        for (n, d) in [(25u32, 1u32), (16, 1), (47, 1)] {
            raw.extend_from_slice(&n.to_le_bytes());
            raw.extend_from_slice(&d.to_le_bytes());
        }

        // Parse original metadata
        let mut meta = ImageMetadata::from_raw(Some(raw), None);
        let s = meta.summary();
        assert_eq!(s.make, "SONY");
        assert_eq!(s.model, "ILCE-7M4");
        assert_eq!(s.orientation, 6);
        assert_eq!(s.exposure_time, "1/250s");
        assert_eq!(s.f_number, "f/2.8");
        assert_eq!(s.iso, "ISO 400");
        assert!(s.has_gps);

        // Edit Artist + Copyright & Export with GPS stripped!
        meta.artist = Some("Studio Photographer".into());
        meta.copyright = Some("© 2026 Studio".into());
        let exported = meta.build_export_exif(2000, 3000, true).expect("export exif");
        let after = parse_exif_summary(&exported);
        assert_eq!(after.make, "SONY");
        assert_eq!(after.model, "ILCE-7M4");
        assert_eq!(after.exposure_time, "1/250s");
        assert_eq!(after.f_number, "f/2.8");
        assert_eq!(after.iso, "ISO 400");
        assert_eq!(after.orientation, 1, "Orientation must reset to 1 after auto-orient!");
        assert_eq!(after.artist, "Studio Photographer");
        assert_eq!(after.copyright, "© 2026 Studio");
        assert!(!after.has_gps, "GPS must be completely scrubbed when strip_gps=true!");
    }
}
