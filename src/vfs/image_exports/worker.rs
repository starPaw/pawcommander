//! One short-lived ImageIO process per image. It receives buffers, not names.
use super::{Info, Options, MAX_INPUT, MAX_OUTPUT};
#[cfg(not(test))]
use crate::preview::helper::Process;
use crate::{
    i18n::text,
    operations::{Cancellation, TransferError},
    preview::helper::{read_message, read_size, write_blob, write_message},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    time::Duration,
};

#[repr(C)]
#[derive(Default)]
struct Encoded {
    width: u32,
    height: u32,
    output_width: u32,
    output_height: u32,
    orientation: u32,
    transparency: u32,
    bytes: *mut u8,
    length: usize,
}

unsafe extern "C" {
    fn paw_encode_image(
        bytes: *const u8,
        length: usize,
        edge: u32,
        format: u32,
        quality: u32,
        output: *mut Encoded,
    ) -> i32;
}

impl Drop for Encoded {
    fn drop(&mut self) {
        // SAFETY: ImageIO bridge returns either null or its own malloc copy.
        unsafe {
            libc::free(self.bytes.cast());
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum Problem {
    Input,
    Multiple,
    Dimensions,
    Encode,
    Large,
    Metadata,
    Stopped,
}

impl Problem {
    fn message(self) -> &'static str {
        match self {
            Self::Input => text!("Изображение повреждено или его формат не поддерживается."),
            Self::Multiple => text!("Анимация и многостраничные изображения не поддерживаются."),
            Self::Dimensions => {
                text!("Не более 8192 пикселей по стороне и 16 мегапикселей на изображение.")
            }
            Self::Encode => text!("Не удалось создать или проверить изображение."),
            Self::Metadata => text!("В копии обнаружены лишние данные или проверка метаданных не завершена. Файл не создан."),
            Self::Large => text!("Новая копия превышает 64 МиБ."),
            Self::Stopped => {
                text!("Процесс обработки изображения остановлен или превысил лимит ресурсов.")
            }
        }
    }
}

type Payload = Result<(Info, Vec<u8>), Problem>;

fn convert(input: &[u8], options: Options) -> Payload {
    if input.is_empty() || input.len() > MAX_INPUT || !options.valid() {
        return Err(Problem::Input);
    }
    let clean = options.format == super::Format::CleanPng;
    let format = if clean {
        super::Format::Png
    } else {
        options.format
    };
    let mut image = Encoded::default();
    // SAFETY: Input is borrowed only for this call and the C layout matches
    // PawEncodedImage. No output pointer is used unless the call succeeds.
    let code = unsafe {
        paw_encode_image(
            input.as_ptr(),
            input.len(),
            options.edge,
            format as u32,
            options.quality,
            &mut image,
        )
    };
    match code {
        0 => (),
        1 => return Err(Problem::Input),
        2 => return Err(Problem::Multiple),
        3 => return Err(Problem::Dimensions),
        5 => return Err(Problem::Large),
        _ => return Err(Problem::Encode),
    }
    if image.bytes.is_null() || !(1..=MAX_OUTPUT).contains(&image.length) {
        return Err(Problem::Encode);
    }
    // SAFETY: The bridge owns and initialized this exact allocation. Copy
    // before Encoded releases the native memory.
    let bytes = unsafe { std::slice::from_raw_parts(image.bytes, image.length) }.to_vec();
    let (metadata, bytes) = if clean {
        let personal = super::privacy::groups(input, false).ok_or(Problem::Metadata)?;
        let cleaned = super::privacy::strip(&bytes, [image.output_width, image.output_height])
            .ok_or(Problem::Metadata)?;
        (personal, cleaned)
    } else {
        (0, bytes)
    };
    let info = Info {
        original: [image.width, image.height],
        size: [image.output_width, image.output_height],
        orientation: image.orientation,
        transparent: image.transparency != 0,
        metadata,
        bytes: bytes.len(),
    };
    Ok((info, bytes))
}

fn read_bytes(input: &mut impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let size = read_size(input)?;
    if !(1..=limit).contains(&size) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn within_budget() -> bool {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v0>::uninit();
    // SAFETY: Query only this process with the matching Darwin v0 layout.
    let status = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V0,
            info.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return false;
    }
    // SAFETY: Successful Darwin call initialized the supplied struct.
    let info = unsafe { info.assume_init() };
    info.ri_phys_footprint.max(info.ri_resident_size) <= 640 * 1024 * 1024
}

fn serve() -> io::Result<()> {
    for (resource, limit) in [
        (libc::RLIMIT_CPU, 20),
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_FSIZE, 0),
    ] {
        let limits = libc::rlimit {
            rlim_cur: limit,
            rlim_max: limit,
        };
        // SAFETY: Applies to the disposable image worker only.
        if unsafe { libc::setrlimit(resource, &limits) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    std::thread::Builder::new()
        .name("image-memory".into())
        .spawn(|| loop {
            if !within_budget() {
                std::process::exit(2);
            }
            std::thread::sleep(Duration::from_millis(25));
        })?;
    let mut input = io::stdin().lock();
    let options: Options = read_message(&mut input)?;
    let bytes = read_bytes(&mut input, MAX_INPUT)?;
    let result = convert(&bytes, options);
    let mut output = io::stdout().lock();
    write_message(&mut output, &result.as_ref().map(|(info, _)| info))?;
    if let Ok((_, payload)) = result {
        write_blob(&mut output, &payload)?;
    }
    Ok(())
}

pub(crate) fn run() -> i32 {
    if serve().is_ok() {
        0
    } else {
        1
    }
}

#[cfg(not(test))]
fn process(input: &[u8], options: Options, cancel: &Cancellation) -> io::Result<Payload> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.arg(super::WORKER_ARG).env_clear().current_dir("/");
    let mut helper = Process::spawn(&mut command)?;
    let (mut send, mut receive) = helper.pipes(Duration::from_secs(30), cancel);
    write_message(&mut send, &options)?;
    write_blob(&mut send, input)?;
    let reply: Result<Info, Problem> = read_message(&mut receive)?;
    Ok(match reply {
        Ok(info) => Ok((info, read_bytes(&mut receive, MAX_OUTPUT)?)),
        Err(error) => Err(error),
    })
}

pub(super) fn encode(
    input: &[u8],
    options: Options,
    cancel: &Cancellation,
) -> Result<(Info, Vec<u8>), TransferError> {
    cancel.check()?;
    #[cfg(not(test))]
    let payload = process(input, options, cancel).unwrap_or(Err(Problem::Stopped));
    #[cfg(test)]
    let payload = convert(input, options);
    cancel.check()?;
    let (info, bytes) = payload.map_err(Problem::message)?;
    if !info.valid(options, &bytes) {
        return Err(Problem::Encode.message().into());
    }
    Ok((info, bytes))
}
