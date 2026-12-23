use super::*;
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::{
    DataExchange::*,
    Memory::*,
    Ole::{CF_DIB, CF_UNICODETEXT},
};
const QR: &str = "Нужен один читаемый QR-код (PNG, JPEG или BMP).";
const EMPTY: &str = "Скопируйте текст подписки или изображение QR.";
const MAX: usize = 24 * 1024 * 1024;
pub(super) fn image_file(path: &Path) -> bool {
    path.extension().and_then(|v| v.to_str()).is_some_and(|v| {
        matches!(
            v.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "bmp"
        )
    })
}
fn decode(bytes: Vec<u8>) -> Res<String> {
    if bytes.len() > MAX {
        return Err("Изображение больше 24 МиБ.");
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| QR)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(5000);
    limits.max_image_height = Some(5000);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let gray = reader.decode().map_err(|_| QR)?.into_luma8();
    if gray.width() < 21 || gray.height() < 21 {
        return Err(QR);
    }
    let mut img = rqrr::PreparedImage::prepare(gray);
    let grids = img.detect_grids();
    if grids.len() != 1 {
        return Err(QR);
    }
    let (_, text) = grids[0].decode().map_err(|_| QR)?;
    profile::source(&text)
}
enum Clip {
    Text(String),
    Image(Vec<u8>),
}
fn clipboard(h: HWND) -> Res<Clip> {
    let (format, data) = unsafe {
        if OpenClipboard(h) == 0 {
            return Err("Буфер обмена занят. Повторите вставку.");
        }
        let format = if IsClipboardFormatAvailable(CF_UNICODETEXT as u32) != 0 {
            CF_UNICODETEXT
        } else {
            CF_DIB
        };
        let m = GetClipboardData(format as u32);
        if m.is_null() {
            CloseClipboard();
            return Err(EMPTY);
        }
        let n = GlobalSize(m);
        if n == 0 || n > MAX {
            CloseClipboard();
            return Err(EMPTY);
        }
        let p = GlobalLock(m);
        if p.is_null() {
            CloseClipboard();
            return Err(EMPTY);
        }
        let b = std::slice::from_raw_parts(p as *const u8, n).to_vec();
        GlobalUnlock(m);
        CloseClipboard();
        (format, b)
    };
    if format == CF_UNICODETEXT {
        let units = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .take_while(|&n| n != 0)
            .collect::<Vec<_>>();
        let s = String::from_utf16(&units).map_err(|_| EMPTY)?;
        Ok(Clip::Text(s))
    } else {
        if data.len() < 40 {
            return Err(QR);
        }
        let header = u32::from_le_bytes(data[..4].try_into().unwrap());
        let depth = u16::from_le_bytes(data[14..16].try_into().unwrap());
        let compression = u32::from_le_bytes(data[16..20].try_into().unwrap());
        if !matches!(header, 40 | 108 | 124)
            || !matches!(depth, 24 | 32)
            || !matches!(compression, 0 | 3)
        {
            return Err(QR);
        }
        let off = 14
            + header
            + if header == 40 && compression == 3 {
                12
            } else {
                0
            };
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&(data.len() as u32 + 14).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&off.to_le_bytes());
        bmp.extend(data);
        Ok(Clip::Image(bmp))
    }
}
pub(super) fn copy_text(h: HWND, text: &str) -> bool {
    let units = wide(text);
    let bytes = units.len() * 2;
    unsafe {
        if OpenClipboard(h) == 0 {
            return false;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), ptr.cast::<u16>(), units.len());
        GlobalUnlock(mem);
        let ok = !SetClipboardData(CF_UNICODETEXT as u32, mem).is_null();
        if !ok {
            GlobalFree(mem);
        }
        CloseClipboard();
        ok
    }
}
impl Ui {
    pub(super) fn paste_and_load(self, s: &mut State) {
        match clipboard(self.0) {
            Ok(Clip::Text(text)) => {
                let source = match profile::source(&text) {
                    Ok(v) => v,
                    Err(e) => return self.message(e),
                };
                if source.encode_utf16().count() > 65535 || source.contains(['\n', '\r']) {
                    self.begin_import(s, move || {
                        Ok(Loaded {
                            list: profile::parse(&source)?,
                            entry: None,
                            remember: false,
                        })
                    });
                    return;
                }
                self.import_source(s, source, true);
            }
            Ok(Clip::Image(b)) => self.qr_start(s, move || decode(b)),
            Err(e) => self.message(e),
        }
    }
    fn prompt_source(self, s: &mut State, text: String) {
        let source = match profile::source(&text) {
            Ok(v) => v,
            Err(e) => return self.message(e),
        };
        if source.encode_utf16().count() > 65535 || source.contains(['\n', '\r']) {
            self.begin_import(s, move || {
                Ok(Loaded {
                    list: profile::parse(&source)?,
                    entry: None,
                    remember: false,
                })
            });
            return;
        }
        let prompt = if let Some(u) = url::Url::parse(&source)
            .ok()
            .filter(|u| u.scheme() == "https")
        {
            if s.engine.is_some() {
                let question = format!(
                    "Загрузить и сохранить подписку {}? Текущее подключение останется активным.",
                    u.host_str().unwrap_or("")
                );
                if unsafe {
                    MessageBoxW(
                        self.0,
                        wide(&question).as_ptr(),
                        w!("Лето · Подписка"),
                        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                    )
                } == IDYES
                {
                    self.import_source(s, source, true);
                }
                return;
            }
            format!(
                "Подписка: {}. Проверьте адрес и нажмите «Загрузить».",
                u.host_str().unwrap_or("")
            )
        } else {
            if s.engine.is_some() {
                self.message("Для добавления ключа из QR сначала отключите VPN.");
                return;
            }
            "Ключ вставлен. Нажмите «Загрузить».".into()
        };
        self.edit_source(s);
        self.set(101, &source);
        self.message(&prompt);
    }
    pub(super) fn paste(self, s: &mut State) {
        match clipboard(self.0) {
            Ok(Clip::Text(text)) => self.prompt_source(s, text),
            Ok(Clip::Image(b)) => self.qr_start(s, move || decode(b)),
            Err(e) => self.message(e),
        }
    }
    pub(super) fn qr_file(self, s: &mut State, path: PathBuf) {
        self.qr_start(s, move || {
            use std::io::Read;
            let mut data = Vec::new();
            std::fs::File::open(path)
                .map_err(|_| QR)?
                .take(MAX as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|_| QR)?;
            decode(data)
        })
    }
    fn qr_start(self, s: &mut State, f: impl FnOnce() -> Res<String> + Send + 'static) {
        s.qr = Some(job(self, QR_READY, f));
        self.message("Читаю QR локально…");
        self.refresh(s)
    }
    pub(super) fn qr_done(self, s: &mut State) {
        let Some(rx) = s.qr.take() else { return };
        match rx.try_recv().unwrap_or(Err(QR)) {
            Ok(text) => self.prompt_source(s, text),
            Err(e) => self.message(e),
        }
        self.refresh(s)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_qr_roundtrip() {
        let text = "https://example.org/qr-unit-test";
        let code = qrcode::QrCode::new(text).unwrap();
        let n = code.width();
        let size = ((n + 8) * 6) as u32;
        let mut img = image::GrayImage::from_pixel(size, size, image::Luma([255]));
        for y in 0..n {
            for x in 0..n {
                if code[(x, y)] == qrcode::Color::Dark {
                    for j in 0..6 {
                        for i in 0..6 {
                            img.put_pixel(
                                ((x + 4) * 6 + i) as u32,
                                ((y + 4) * 6 + j) as u32,
                                image::Luma([0]),
                            )
                        }
                    }
                }
            }
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        assert_eq!(decode(buf.into_inner()).unwrap(), text);
        assert!(decode(vec![0; 64]).is_err());
    }
}
