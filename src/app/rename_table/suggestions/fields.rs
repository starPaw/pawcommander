//! Conservative, label-based extraction. Never use a path, filesystem date,
//! arbitrary first line or recipient name to fill a missing document field.
use crate::name_match::normalize;
use chrono::NaiveDate;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Debug)]
pub(super) struct Fact {
    pub(super) value: String,
    pub(super) line: String,
    pub(super) page: usize,
    pub(super) optical: bool,
}

#[derive(Default, Debug)]
pub(super) enum Field {
    #[default]
    Missing,
    Found(Fact),
    Ambiguous,
}

impl Field {
    fn add(&mut self, new: Fact) {
        match self {
            Self::Missing => *self = Self::Found(new),
            Self::Found(first) if normalize(&first.value) != normalize(&new.value) => {
                *self = Self::Ambiguous
            }
            _ => {}
        }
    }

    pub(super) fn fact(&self) -> Option<&Fact> {
        if let Self::Found(item) = self {
            Some(item)
        } else {
            None
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Fields {
    pub(super) kind: Field,
    pub(super) date: Field,
    pub(super) organization: Field,
}

impl Fields {
    pub(super) fn add_page(&mut self, page: usize, text: &str, optical: bool) {
        static KIND: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)^(?:(?:document type|type|тип документа|вид документа|typ dokumentu)\s*:\s*)?(tax invoice|invoice|receipt|contract|agreement|bank statement|purchase order|сч[её]т-фактура|сч[её]т на оплату|сч[её]т|договор|квитанция|акт выполненных работ|плат[её]жное поручение|faktura|smlouva|účtenka|daňový doklad)(?:$|\s*[:#№]|\s+(?:no\.?\s|č\.\s|[0-9]))"
        ).unwrap()
        });
        static DATE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)^(invoice date|date of issue|issue date|date issued|document date|issued|date|дата выставления|дата выдачи|дата документа|дата сч[её]та|дата|datum vystavení|datum)\s*(?:[:—]| - |\s)\s*(.+)$"
        ).unwrap()
        });
        static ORGANIZATION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)^(seller|supplier|vendor|company|issuer|organisation|organization|компания|организация|продавец|поставщик|исполнитель|dodavatel|společnost|prodejce)\s*(?::| — | - )\s*(.+)$"
        ).unwrap()
        });
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty()
                || line.len() > 512
                || line.chars().any(|c| c.is_control() && c != '\t')
            {
                continue;
            }
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            let fact = |value: String| Fact {
                value,
                line: line.clone(),
                page,
                optical,
            };
            if let Some(parts) = KIND.captures(&line) {
                self.kind.add(fact(parts[1].to_owned()));
            } else if let Some(parts) = DATE.captures(&line)
                && let Some(date) = parse_date(&parts[2])
            {
                self.date.add(fact(date));
            } else if let Some(parts) = ORGANIZATION.captures(&line)
                && let Some(company) = organization(&parts[2])
            {
                self.organization.add(fact(company.to_owned()));
            }
        }
    }

    pub(super) fn all(&self) -> [&Field; 3] {
        [&self.kind, &self.date, &self.organization]
    }

    pub(super) fn complete(&self) -> bool {
        self.all().iter().all(|field| field.fact().is_some())
    }

    pub(super) fn name(&self, extension: &str) -> Option<String> {
        if !extension.eq_ignore_ascii_case("pdf") {
            return None;
        }
        let fields = self
            .all()
            .into_iter()
            .filter_map(Field::fact)
            .map(|field| field.value.as_str())
            .collect::<Vec<_>>();
        if fields.is_empty() {
            return None;
        }
        let name = format!("{}.{}", fields.join(" - ").trim_end_matches('.'), extension);
        (name.len() <= 240).then_some(name)
    }
}

fn organization(input: &str) -> Option<&str> {
    let value = input.trim().trim_end_matches([',', ';']).trim();
    if value.len() > 130
        || value.chars().filter(|c| c.is_alphabetic()).count() < 2
        || !value
            .chars()
            .all(|c| c.is_alphanumeric() || " .,'’&-()«»“”\u{2011}".contains(c))
        || value.starts_with('.')
        || value
            .as_bytes()
            .windows(5)
            .any(|s| s.iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    let lower = normalize(value);
    if matches!(
        lower.as_ref(),
        "unknown"
            | "none"
            | "null"
            | "not specified"
            | "нет"
            | "не указано"
            | "neuvedeno"
            | "na"
            | "n.a."
    ) || lower
        .split_whitespace()
        .any(|s| matches!(s, "iban" | "vat" | "инн" | "кпп" | "огрн" | "ičo" | "dič"))
    {
        return None;
    }
    Some(value)
}

fn parse_date(value: &str) -> Option<String> {
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})|([0-9]{1,2})\.\s*([0-9]{1,2})\.\s*([0-9]{4}))$"
    ).unwrap()
    });
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:([0-9]{1,2})\.? ([\p{L}]+)|([\p{L}]+) ([0-9]{1,2}),?) ([0-9]{4})$")
            .unwrap()
    });
    let input = value.trim().trim_end_matches(" г.").trim_end_matches(" г");
    let (year, month, day) = if let Some(parts) = NUMBERS.captures(input) {
        if parts.get(1).is_some() {
            (
                parts[1].parse().ok()?,
                parts[2].parse().ok()?,
                parts[3].parse().ok()?,
            )
        } else {
            (
                parts[6].parse().ok()?,
                parts[5].parse().ok()?,
                parts[4].parse().ok()?,
            )
        }
    } else {
        let parts = WORDS.captures(input)?;
        let month = normalize(parts.get(2).or_else(|| parts.get(3))?.as_str());
        let month = match month.as_ref() {
            "january" | "января" | "ledna" => 1,
            "february" | "февраля" | "února" => 2,
            "march" | "марта" | "března" => 3,
            "april" | "апреля" | "dubna" => 4,
            "may" | "мая" | "května" => 5,
            "june" | "июня" | "června" => 6,
            "july" | "июля" | "července" => 7,
            "august" | "августа" | "srpna" => 8,
            "september" | "сентября" | "září" => 9,
            "october" | "октября" | "října" => 10,
            "november" | "ноября" | "listopadu" => 11,
            "december" | "декабря" | "prosince" => 12,
            _ => return None,
        };
        (
            parts[5].parse().ok()?,
            month,
            parts
                .get(1)
                .or_else(|| parts.get(4))?
                .as_str()
                .parse()
                .ok()?,
        )
    };
    (year > 0).then_some(())?;
    Some(NaiveDate::from_ymd_opt(year, month, day)?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labelled_english_russian_and_czech_values_include_the_exact_evidence() {
        for (text, expected) in [
            (
                "Invoice #31\nCompany: North Bay Ltd\nInvoice date: April 5, 2025",
                "Invoice - 2025-04-05 - North Bay Ltd.PDF",
            ),
            (
                "Счёт № 2\nДата: 27 марта 2025 г.\nПоставщик: ООО «Север»",
                "Счёт - 2025-03-27 - ООО «Север».PDF",
            ),
            (
                "Faktura č. 7\nDatum vystavení: 1. 2. 2025\nDodavatel: Český obchod s.r.o.",
                "Faktura - 2025-02-01 - Český obchod s.r.o.PDF",
            ),
        ] {
            let mut fields = Fields::default();
            fields.add_page(2, text, true);
            assert!(fields.complete());
            assert_eq!(fields.name("PDF").as_deref(), Some(expected));
            let org = fields.organization.fact().unwrap();
            assert!(org.optical && org.page == 2 && text.contains(&org.line));
        }
    }
    #[test]
    fn absent_fields_and_unlabelled_text_never_get_guessed() {
        let mut fields = Fields::default();
        fields.add_page(1,"ACME STUDIOS\nDue date: 2025-03-04\nCustomer: Other Co\nDate: 05/06/2026\nInvoice requested",false);
        assert!(fields.name("pdf").is_none());
        fields.add_page(2, "Receipt\nDate: 2024-02-29", false);
        assert_eq!(
            fields.name("pdf").as_deref(),
            Some("Receipt - 2024-02-29.pdf")
        );
        assert!(!fields.complete());
        assert!(fields.name("png").is_none());
    }
    #[test]
    fn duplicates_agree_but_conflicts_and_invalid_dates_are_omitted() {
        let mut fields = Fields::default();
        fields.add_page(1, "Contract\nDate: 2025-02-29\nSeller: Alpha", false);
        assert_eq!(fields.name("pdf").as_deref(), Some("Contract - Alpha.pdf"));
        fields.add_page(2, "CONTRACT\nDate: 2025-04-08\nSupplier: Beta", true);
        assert!(matches!(fields.organization, Field::Ambiguous));
        fields.add_page(3, "Date: 2025-08-08\nSeller: Alpha", false);
        assert!(matches!(fields.date, Field::Ambiguous));
        assert_eq!(fields.name("pdf").as_deref(), Some("Contract.pdf"));
    }
    #[test]
    fn paths_identifiers_urls_and_placeholders_are_not_organization_names() {
        for value in [
            "../other",
            "company@example.org",
            "C:\\bad",
            "Unknown",
            "ООО Север ИНН 123",
            "Name 12345",
            "Alpha\u{202e}Beta",
            "http://example",
            "N/A",
        ] {
            let mut fields = Fields::default();
            fields.add_page(1, &format!("Company: {value}"), false);
            assert!(fields.name("pdf").is_none(), "{value}");
        }
    }
}
