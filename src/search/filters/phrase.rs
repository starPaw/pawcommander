//! Explicit, local translation of a short phrase into editable search fields.
//! Unknown words and duplicate constraints invalidate the entire proposal.
use super::{EntryType, FilterInput, SizeUnit};
use crate::i18n::text;
use chrono::{Days, Local, NaiveDate};
use eframe::egui;
use std::path::PathBuf;

#[derive(Default)]
pub(in crate::search) struct Draft {
    input: String,
    problem: Option<String>,
    focused: bool,
}

#[derive(Default)]
struct Plan {
    filters: FilterInput,
    downloads: bool,
}

pub(in crate::search) enum Response {
    Editing,
    Cancel,
    Apply(FilterInput, Option<PathBuf>),
}

fn count(number: &str) -> Option<u64> {
    match number {
        "one" | "одну" | "один" | "одна" | "jeden" | "jednu" => Some(1),
        "two" | "две" | "два" | "dva" | "dvě" => Some(2),
        "three" | "три" | "tři" => Some(3),
        _ if number.bytes().all(|c| c.is_ascii_digit()) => number.parse().ok(),
        _ => None,
    }
}

fn unit(word: &str) -> Option<u64> {
    Some(match word {
        "b" | "б" | "bytes" | "байт" => 1,
        "kb" | "кб" => 1_000,
        "mb" | "мб" => 1_000_000,
        "gb" | "гб" => 1_000_000_000,
        "kib" | "киб" => 1024,
        "mib" | "миб" => 1024 * 1024,
        "gib" | "гиб" => 1024 * 1024 * 1024,
        _ => return None,
    })
}

fn recent(words: &[&str]) -> Option<(u64, usize)> {
    let (number, period, used) = match words {
        [first, second, ..] if count(first).is_some() => (count(first)?, *second, 2),
        [first, ..] => (1, *first, 1),
        _ => return None,
    };
    let length = match period {
        "days" | "day" | "дней" | "день" | "дня" | "den" | "dny" | "dní" => 1,
        "weeks" | "week" | "недели" | "неделю" | "недель" | "неделя" | "týden" | "týdny"
        | "týdnů" => 7,
        _ => return None,
    };
    let days = number.checked_mul(length)?;
    (1..=36_500).contains(&days).then_some((days, used))
}

fn size(words: &[&str]) -> Option<(u64, usize)> {
    let first = *words.first()?;
    let split = first
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(first.len());
    let (amount, suffix) = first.split_at(split);
    let (name, used) = if suffix.is_empty() {
        (*words.get(1)?, 2)
    } else {
        (suffix, 1)
    };
    Some((count(amount)?.checked_mul(unit(name)?)?, used))
}

fn ambiguous() -> String {
    text!("Укажите один формат, одну папку, один период и не более двух границ размера.").into()
}

fn parse(input: &str, today: NaiveDate) -> Result<Plan, String> {
    if input.len() > 1024 {
        return Err(text!("Сократите запрос до 1024 байт.").into());
    }
    // Detect decimal separators before stripping punctuation. In particular,
    // neither ".5 MB" nor ",5 МБ" may turn into a five-megabyte threshold.
    if input
        .as_bytes()
        .windows(2)
        .any(|pair| matches!(pair[0], b',' | b'.') && pair[1].is_ascii_digit())
    {
        return Err(text!("Укажите целое число. Вместо 0,5 МБ введите 500 КБ.").into());
    }
    let normalized = input.to_lowercase().replace('>', " > ").replace('<', " < ");
    let tokens: Vec<_> = normalized
        .split_whitespace()
        .map(|w| w.trim_matches([',', '?', '!', '.']))
        .filter(|w| !w.is_empty())
        .collect();
    let mut rest = tokens.as_slice();
    let mut plan = Plan::default();
    let mut start = None;
    let mut end = today;
    let mut lower = None;
    let mut upper = None;
    let mut extension = None;
    while let Some((&word, tail)) = rest.split_first() {
        rest = tail;
        match word {
            "find"
            | "show"
            | "all"
            | "the"
            | "files"
            | "file"
            | "in"
            | "my"
            | "from"
            | "for"
            | "and"
            | "modified"
            | "during"
            | "folder"
            | "найди"
            | "покажи"
            | "все"
            | "файлы"
            | "файл"
            | "из"
            | "в"
            | "папке"
            | "папки"
            | "и"
            | "изменённые"
            | "измененные"
            | "najdi"
            | "zobraz"
            | "všechny"
            | "soubory"
            | "ve"
            | "v"
            | "složce"
            | "a"
            | "změněné" => {}
            "которые" | "который"
                if matches!(
                    rest,
                    ["я", "скачал" | "скачала" | "загрузил" | "загрузила", ..]
                ) =>
            {
                if plan.downloads {
                    return Err(ambiguous());
                }
                plan.downloads = true;
                rest = &rest[2..];
            }
            "i" if matches!(rest, ["downloaded", ..]) => {
                if plan.downloads {
                    return Err(ambiguous());
                }
                plan.downloads = true;
                rest = &rest[1..];
            }
            "downloads"
            | "downloaded"
            | "скачанные"
            | "загруженные"
            | "загрузки"
            | "загрузках"
            | "загрузок"
            | "stažené"
            | "stažených" => {
                if plan.downloads {
                    return Err(ambiguous());
                }
                plan.downloads = true;
            }
            "pdf" | "doc" | "docx" | "xlsx" | "xls" | "pptx" | "zip" | "7z" | "tar" | "png"
            | "jpg" | "jpeg" | "heic" | "gif" | "mp3" | "mp4" | "mov" | "md" | "txt" | "log"
            | "json" | "csv" | "rs" | "py" => {
                if extension.replace(word).is_some() {
                    return Err(ambiguous());
                }
            }
            ">" | "<" | "larger" | "bigger" | "smaller" | "under" | "over" | "above" | "below"
            | "больше" | "свыше" | "меньше" | "крупнее" | "větší" | "menší" | "nad" | "pod" =>
            {
                if matches!(rest.first(), Some(&("than" | "чем" | "než"))) {
                    rest = &rest[1..];
                }
                let invalid =
                    || text!("Проверьте размер и единицу, например 5 МБ или 10 МиБ.").to_owned();
                let (n, used) = size(rest).ok_or_else(invalid)?;
                rest = &rest[used..];
                let prior = if matches!(
                    word,
                    ">" | "larger"
                        | "bigger"
                        | "over"
                        | "above"
                        | "больше"
                        | "свыше"
                        | "крупнее"
                        | "větší"
                        | "nad"
                ) {
                    lower.replace(n.checked_add(1).ok_or_else(invalid)?)
                } else {
                    upper.replace(n.checked_sub(1).ok_or_else(invalid)?)
                };
                if prior.is_some() {
                    return Err(ambiguous());
                }
            }
            "за" | "last" | "past" | "za" | "poslední" | "posledních" | "последние"
            | "последнюю" | "последний" => {
                if start.is_some() {
                    return Err(ambiguous());
                }
                if matches!(word, "за" | "za")
                    && matches!(
                        rest.first(),
                        Some(
                            &("последние"
                                | "последнюю"
                                | "последний"
                                | "poslední"
                                | "posledních")
                        )
                    )
                {
                    rest = &rest[1..];
                }
                let invalid = || {
                    text!("Укажите период в днях или неделях, например за две недели.").to_owned()
                };
                let (days, used) = recent(rest).ok_or_else(invalid)?;
                rest = &rest[used..];
                start = Some(
                    today
                        .checked_sub_days(Days::new(days - 1))
                        .ok_or_else(invalid)?,
                );
            }
            "сегодня" | "вчера" | "today" | "yesterday" | "dnes" | "včera" => {
                if start.is_some() {
                    return Err(ambiguous());
                }
                if matches!(word, "вчера" | "yesterday" | "včera") {
                    end = today.pred_opt().ok_or_else(ambiguous)?;
                }
                start = Some(end);
            }
            _ => {
                return Err(format!(
                    "{} «{}»",
                    text!("Уточните слово"),
                    word.escape_debug()
                ))
            }
        }
    }
    if extension.is_none() && start.is_none() && lower.is_none() && upper.is_none() {
        return Err(text!("Добавьте формат, дату изменения или размер файла.").into());
    }
    plan.filters = FilterInput {
        extension: extension.unwrap_or_default().into(),
        entry_type: EntryType::File,
        size_unit: SizeUnit::Bytes,
        minimum_size: lower.map(|n| n.to_string()).unwrap_or_default(),
        maximum_size: upper.map(|n| n.to_string()).unwrap_or_default(),
        modified_from: start.map(|d| d.to_string()).unwrap_or_default(),
        modified_through: start.map(|_| end.to_string()).unwrap_or_default(),
        ..FilterInput::default()
    };
    plan.filters.parse(super::FolderTarget::Name)?;
    Ok(plan)
}

impl Draft {
    pub(in crate::search) fn show(&mut self, ui: &mut egui::Ui) -> Response {
        ui.heading(text!("Поиск обычной фразой"));
        ui.label(text!("Пример запроса"));
        let example = text!("PDF свыше 5 МБ за две недели в загрузках");
        if ui.link(example).clicked() {
            self.input = example.into();
            self.problem = None;
        }
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.input)
                .desired_width(ui.available_width())
                .char_limit(1024),
        );
        ui.ctx()
            .accesskit_node_builder(field.id, |node| node.set_label(text!("Фраза для фильтров")));
        if !self.focused {
            field.request_focus();
            self.focused = true;
        }
        if field.changed() {
            self.problem = None;
        }
        ui.small(text!("Скачанные файлы ищем в «Загрузках» по дате изменения. Период включает сегодня. МБ означает 1 000 000 байт. Новые фильтры заменят прежние, исключения останутся. Проверьте поля и нажмите «Найти»."));
        let mut submit = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            submit |= ui.button(text!("Разобрать фразу")).clicked();
            cancel = ui.button(text!("Отмена")).clicked();
        });
        if cancel {
            return Response::Cancel;
        }
        if submit {
            let result = parse(&self.input, Local::now().date_naive()).and_then(|plan| {
                let folder = if plan.downloads {
                    Some(
                        dirs::download_dir()
                            .filter(|p| p.is_absolute())
                            .ok_or_else(|| {
                                text!("Не удалось определить путь к папке загрузок.").to_owned()
                            })?,
                    )
                } else {
                    None
                };
                Ok(Response::Apply(plan.filters, folder))
            });
            match result {
                Ok(response) => return response,
                Err(problem) => self.problem = Some(problem),
            }
        }
        if let Some(message) = &self.problem {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        Response::Editing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 1, 7).unwrap()
    }

    #[test]
    fn phrase_preview_has_inclusive_local_dates_and_strict_decimal_bytes() {
        for input in [
            "найди PDF свыше 5 МБ за две недели в загрузках",
            "Найди PDF больше 5 МБ, которые я скачал за последние две недели.",
            "Find PDF files larger than 5 MB in Downloads from the last two weeks",
            "Najdi PDF větší než 5 MB za poslední dva týdny ve složce Stažené",
        ] {
            let plan = parse(input, today()).unwrap();
            assert!(plan.downloads);
            assert_eq!(plan.filters.extension, "pdf");
            assert_eq!(plan.filters.minimum_size, "5000001");
            assert_eq!(plan.filters.modified_from, "2025-12-25");
            assert_eq!(plan.filters.modified_through, "2026-01-07");
        }
    }

    #[test]
    fn phrase_rejects_fractional_limits_before_trimming_punctuation() {
        for input in [
            "PDF over .5 MB",
            "PDF >.5MB",
            "PDF свыше ,5 МБ",
            "PDF меньше 0,5МБ",
            "PDF pod ,5 MB",
            "PNG under 1.5 MiB",
        ] {
            assert_eq!(
                parse(input, today()).err().as_deref(),
                Some(text!("Укажите целое число. Вместо 0,5 МБ введите 500 КБ.")),
                "{input}"
            );
        }
        let plan = parse(".PDF, over 500 KB.", today()).unwrap();
        assert_eq!(plan.filters.minimum_size, "500001");
    }

    #[test]
    fn phrase_invalid_or_ambiguous_never_broadens_search() {
        for word in [
            "PDF or JPEG",
            "pdf jpg",
            "recent photos",
            "PDF 5 MB",
            "PDF >= 2 МБ",
            "pdf > 42",
            "pdf > 6mb < 6mb",
            "pdf  <0b",
            "файлы вчера сегодня",
            "за 0 дней",
            "в загрузках",
            "найди",
            "PDF over 18446744073709551615 GB",
            "png over 1.5gb",
            "pdf not in downloads",
            "из загрузок в загрузках",
            "png вчера или сегодня",
            "за недели две",
        ] {
            assert!(parse(word, today()).is_err(), "{word}");
        }
    }

    #[test]
    fn phrase_mixed_units_are_checked_and_do_not_force_downloads() {
        let plan = parse(".log > 2MiB and < 4 MB yesterday", today()).unwrap();
        assert!(!plan.downloads);
        assert_eq!(plan.filters.minimum_size, "2097153");
        assert_eq!(plan.filters.maximum_size, "3999999");
        assert_eq!(plan.filters.modified_from, "2026-01-06");
        assert_eq!(plan.filters.modified_through, "2026-01-06");
    }
}
