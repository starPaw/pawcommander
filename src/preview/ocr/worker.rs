use super::{
    read_message, read_size, write_blob, write_message, Mode, Problem, Reply, Request, FILE_LIMIT,
    PAGE_BYTES, PAGE_LIMIT,
};
use std::{
    ffi::c_void,
    io::{self, BufReader, BufWriter, Read, Write},
    ptr::NonNull,
};

unsafe extern "C" {
    fn paw_ocr_open(
        bytes: *const u8,
        length: usize,
        pdf: i32,
        pages: *mut usize,
        languages: *mut u32,
        error: *mut i32,
    ) -> *mut c_void;
    fn paw_ocr_page(
        handle: *mut c_void,
        index: usize,
        prefer_embedded: i32,
        buffer: *mut u8,
        capacity: usize,
        length: *mut usize,
        flags: *mut u32,
    ) -> i32;
    fn paw_ocr_close(handle: *mut c_void);
}

struct Native(NonNull<c_void>);
impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: exactly balances paw_ocr_open's retained reference.
        unsafe {
            paw_ocr_close(self.0.as_ptr());
        }
    }
}

fn problem(code: i32) -> Problem {
    match code {
        1 => Problem::Invalid,
        2 => Problem::Protected,
        3 => Problem::Language,
        4 => Problem::Render,
        5 => Problem::Recognition,
        6 => Problem::TooLarge,
        7 => Problem::Redaction,
        _ => Problem::Helper,
    }
}

pub(crate) fn run() -> i32 {
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = BufWriter::new(io::stdout().lock());
    i32::from(serve(&mut input, &mut output).is_err())
}

fn serve(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let pdf: bool = read_message(input)?;
    let size = read_size(input)?;
    if !(1..=FILE_LIMIT).contains(&size) {
        write_message(
            output,
            &Reply::Failed(if size == 0 {
                Problem::Invalid
            } else {
                Problem::TooLarge
            }),
        )?;
        return output.flush();
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    let (mut pages, mut languages, mut error) = (0, 0, 0);
    // SAFETY: the bridge copies the bounded input and initializes all outputs.
    let handle = unsafe {
        paw_ocr_open(
            bytes.as_ptr(),
            bytes.len(),
            pdf.into(),
            &mut pages,
            &mut languages,
            &mut error,
        )
    };
    drop(bytes);
    let Some(document) = NonNull::new(handle).map(Native) else {
        write_message(output, &Reply::Failed(problem(error)))?;
        return output.flush();
    };
    if !(1..=PAGE_LIMIT).contains(&pages) {
        write_message(output, &Reply::Failed(Problem::TooLarge))?;
        return output.flush();
    }
    write_message(output, &Reply::Opened { pages, languages })?;
    output.flush()?;
    let mut buffer = vec![0; PAGE_BYTES];
    loop {
        let Request { page, mode } = match read_message(input) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            other => other?,
        };
        if page >= pages {
            write_message(output, &Reply::Failed(Problem::Invalid))?;
        } else {
            let (mut length, mut flags) = (0, 0);
            // SAFETY: the document lives throughout the call. The bridge
            // writes UTF-8 bytes only within our supplied buffer.
            let error = unsafe {
                paw_ocr_page(
                    document.0.as_ptr(),
                    page,
                    (mode == Mode::PreferEmbedded).into(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut length,
                    &mut flags,
                )
            };
            if error != 0 || length > buffer.len() || flags > 3 {
                write_message(output, &Reply::Failed(problem(error)))?;
            } else {
                write_message(
                    output,
                    &Reply::Page {
                        embedded: flags & 1 != 0,
                        clipped: flags & 2 != 0,
                    },
                )?;
                write_blob(output, &buffer[..length])?;
            }
        }
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(annotation: &str) -> Vec<u8> {
        let contents = "BT /F1 14 Tf 10 40 Td (Private Company) Tj ET\n";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Font << /F1 6 0 R >> >> /Contents 4 0 R /Annots [5 0 R] >>".to_owned(),
            format!("<< /Length {} >>\nstream\n{contents}endstream", contents.len()),
            format!("<< /Type /Annot /Rect [0 20 195 80] /Subtype {annotation} >>"),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        let mut pdf = String::from("%PDF-1.7\n");
        let mut xref = String::from("xref\n0 7\n0000000000 65535 f \n");
        for (index, object) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
        }
        let offset = pdf.len();
        pdf += &format!("{xref}trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF\n");
        pdf.into_bytes()
    }

    fn extract(annotation: &str, mode: Mode) -> Result<String, Problem> {
        let mut input = Vec::new();
        write_message(&mut input, &true).unwrap();
        write_blob(&mut input, &document(annotation)).unwrap();
        write_message(&mut input, &Request { page: 0, mode }).unwrap();
        let mut output = Vec::new();
        serve(&mut input.as_slice(), &mut output).unwrap();
        let mut bytes = output.as_slice();
        assert!(matches!(
            read_message(&mut bytes).unwrap(),
            Reply::Opened { pages: 1, .. }
        ));
        match read_message(&mut bytes).unwrap() {
            Reply::Failed(error) => {
                assert!(
                    bytes.is_empty(),
                    "A refused page must not return any payload"
                );
                Err(error)
            }
            Reply::Page { .. } => {
                let size = read_size(&mut bytes).unwrap();
                assert_eq!(size, bytes.len());
                Ok(String::from_utf8(bytes.to_vec()).unwrap())
            }
            _ => panic!("missing page reply"),
        }
    }

    #[test]
    fn check_redactions_before_exposing_embedded_text_or_ocr_input() {
        assert!(extract("/Link", Mode::PreferEmbedded)
            .unwrap()
            .contains("Private Company"));
        for mode in [Mode::Optical, Mode::PreferEmbedded] {
            assert_eq!(extract("/Redact", mode), Err(Problem::Redaction));
            assert_eq!(extract("(Redact)", mode), Err(Problem::Invalid));
        }
    }
}
