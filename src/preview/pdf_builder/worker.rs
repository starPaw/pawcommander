//! Dedicated child process. The native renderer receives bounded in-memory bytes,
//! no paths, file descriptors for source files, or destination names.
use super::{
    helper::{read_message, read_size, write_blob, write_message},
    Problem, Reply, Request, INPUT_LIMIT, MAX_FILES, MAX_PAGES, OUTPUT_LIMIT, THUMB,
};
use std::{
    ffi::c_void,
    io::{self, Read, Write},
    ptr::NonNull,
};

unsafe extern "C" {
    fn paw_book_new() -> *mut c_void;
    fn paw_book_drop(book: *mut c_void);
    fn paw_book_add(
        book: *mut c_void,
        bytes: *const u8,
        size: usize,
        pdf: i32,
        count: *mut usize,
    ) -> i32;
    fn paw_book_thumb(book: *mut c_void, index: usize, bytes: *mut u8, size: usize) -> i32;
    fn paw_book_export(
        book: *mut c_void,
        order: *const usize,
        count: usize,
        bytes: *mut *const u8,
        size: *mut usize,
    ) -> i32;
}

fn status(result: i32) -> Result<(), Problem> {
    match result {
        0 => Ok(()),
        1 => Err(Problem::Invalid),
        2 => Err(Problem::Protected),
        3 => Err(Problem::TooLarge),
        4 => Err(Problem::Verify),
        6 => Err(Problem::Redactions),
        _ => Err(Problem::Helper),
    }
}
struct Book(NonNull<c_void>);
impl Drop for Book {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of the retained native book.
        unsafe {
            paw_book_drop(self.0.as_ptr());
        }
    }
}
impl Book {
    fn new() -> Result<Self, Problem> {
        // SAFETY: constructor has no preconditions and returns retained storage.
        NonNull::new(unsafe { paw_book_new() })
            .map(Self)
            .ok_or(Problem::Helper)
    }
    fn add(&mut self, bytes: &[u8], pdf: bool) -> Result<usize, Problem> {
        let mut pages = 0;
        // SAFETY: input is copied, count is valid for this synchronous call.
        status(unsafe {
            paw_book_add(
                self.0.as_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                pdf.into(),
                &mut pages,
            )
        })?;
        if !(1..=MAX_PAGES).contains(&pages) {
            return Err(Problem::Invalid);
        }
        Ok(pages)
    }
    fn thumb(&mut self, index: usize) -> Result<Vec<u8>, Problem> {
        let mut pixels = vec![0; THUMB];
        // SAFETY: native code checks the index and exact output buffer length.
        status(unsafe {
            paw_book_thumb(self.0.as_ptr(), index, pixels.as_mut_ptr(), pixels.len())
        })?;
        Ok(pixels)
    }
    fn export(&mut self, order: &[usize]) -> Result<&[u8], Problem> {
        let mut bytes = std::ptr::null();
        let mut size = 0;
        // SAFETY: valid slice and writable out parameters for one synchronous call.
        status(unsafe {
            paw_book_export(
                self.0.as_ptr(),
                order.as_ptr(),
                order.len(),
                &mut bytes,
                &mut size,
            )
        })?;
        if bytes.is_null() || !(1..=OUTPUT_LIMIT).contains(&size) {
            return Err(Problem::Verify);
        }
        // SAFETY: the returned storage belongs to this book until its next mutation.
        Ok(unsafe { std::slice::from_raw_parts(bytes, size) })
    }
}

fn fail(output: &mut impl Write, reason: Problem) -> io::Result<()> {
    write_message(output, &Reply::Error(reason))
}

fn serve(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let mut book = match Book::new() {
        Ok(book) => book,
        Err(error) => return fail(output, error),
    };
    let (mut size, mut pages, mut files) = (0, 0, 0);
    loop {
        match read_message::<Request>(input)? {
            Request::Add { pdf, thumbs } => {
                let len = read_size(input)?;
                if len == 0 || len > INPUT_LIMIT - size || files >= MAX_FILES {
                    return fail(output, Problem::TooLarge);
                }
                size += len;
                files += 1;
                let mut bytes = vec![0; len];
                input.read_exact(&mut bytes)?;
                let count = match book.add(&bytes, pdf) {
                    Ok(count) if count <= MAX_PAGES - pages => count,
                    Ok(_) => return fail(output, Problem::TooLarge),
                    Err(error) => return fail(output, error),
                };
                drop(bytes);
                write_message(output, &Reply::Pages(count))?;
                if thumbs {
                    for i in pages..pages + count {
                        let pixels = match book.thumb(i) {
                            Ok(pixels) => pixels,
                            Err(error) => return fail(output, error),
                        };
                        write_message(output, &Reply::Data)?;
                        write_blob(output, &pixels)?;
                    }
                }
                pages += count;
                output.flush()?;
            }
            Request::Export(order) => {
                let data = match book.export(&order) {
                    Ok(data) => data,
                    Err(error) => return fail(output, error),
                };
                write_message(output, &Reply::Data)?;
                write_blob(output, data)?;
                return output.flush();
            }
        }
    }
}

pub(crate) fn run() -> i32 {
    i32::from(serve(&mut io::stdin().lock(), &mut io::stdout().lock()).is_err())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn swatch(rgb: &str) -> Vec<u8> {
        annotated(rgb, None)
    }
    fn annotated(rgb: &str, subtype: Option<&str>) -> Vec<u8> {
        let references = if subtype.is_some() {
            "/Annots [5 0 R]"
        } else {
            ""
        };
        let stream = format!("{rgb} rg 0 0 100 100 re f\n");
        let mut objects=vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_owned(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> /Contents 4 0 R {references} >>"),
            format!("<< /Length {} >>\nstream\n{stream}endstream",stream.len()),
        ];
        if let Some(subtype) = subtype {
            objects.push(format!(
                "<< /Type /Annot /Rect [10 10 60 60] /Subtype {subtype} >>"
            ));
        }
        let count = objects.len() + 1;
        let mut pdf = String::from("%PDF-1.7\n");
        let mut xref = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for (i, obj) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", pdf.len());
            pdf += &format!("{} 0 obj\n{obj}\nendobj\n", i + 1);
        }
        let offset = pdf.len();
        pdf += &format!(
            "{xref}trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF\n"
        );
        pdf.into_bytes()
    }

    #[test]
    fn refuses_pending_redactions_and_malformed_annotation_subtypes() {
        for (kind, outcome) in [
            ("/Redact", Err(Problem::Redactions)),
            ("(Redact)", Err(Problem::Invalid)),
            ("/Square", Ok(1)),
        ] {
            let mut book = Book::new().unwrap();
            assert_eq!(book.add(&annotated("1 0 0", Some(kind)), true), outcome);
        }
    }

    #[test]
    fn actual_core_graphics_reopens_ordered_selection_and_checks_centers() {
        let mut original = Book::new().unwrap();
        for rgb in ["1 0 0", "0 1 0", "0 0 1"] {
            assert_eq!(original.add(&swatch(rgb), true), Ok(1));
        }
        assert_eq!(original.export(&[0, 0]), Err(Problem::Invalid));
        assert_eq!(original.export(&[3]), Err(Problem::Invalid));
        let bytes = original.export(&[2, 0]).unwrap();
        let mut saved = Book::new().unwrap();
        assert_eq!(saved.add(bytes, true), Ok(2));
        let [w, h] = super::super::DIMENSIONS;
        let start = 4 * ((h / 2) * w + w / 2);
        for (i, channel) in [2, 0].into_iter().enumerate() {
            let thumb = saved.thumb(i).unwrap();
            let rgb = &thumb[start..start + 3];
            assert!(
                rgb[channel] > 200 && rgb[(channel + 1) % 3] < 50 && rgb[(channel + 2) % 3] < 50
            );
        }
    }

    #[test]
    fn rejects_empty_input_out_of_range_pages_and_wrong_file_types() {
        let mut book = Book::new().unwrap();
        assert_eq!(book.export(&[]), Err(Problem::Invalid));
        assert_eq!(book.thumb(0), Err(Problem::Invalid));
        assert_eq!(book.add(b"not an image", false), Err(Problem::Invalid));
        let mut wire = Vec::new();
        write_message(
            &mut wire,
            &Request::Add {
                pdf: true,
                thumbs: true,
            },
        )
        .unwrap();
        wire.extend_from_slice(&((INPUT_LIMIT + 1) as u32).to_le_bytes());
        let mut output = Vec::new();
        serve(&mut wire.as_slice(), &mut output).unwrap();
        assert!(matches!(
            read_message::<Reply>(&mut output.as_slice()).unwrap(),
            Reply::Error(Problem::TooLarge)
        ));
    }
}
