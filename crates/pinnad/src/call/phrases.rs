//! The sentences a satellite says when a call rings, goes unanswered or
//! drops (ADR 0037). They come from a table in the same languages as the
//! baby monitor's (ADR 0046), with English as the fallback.
//!
//! The translations were written without a native speaker's check. They
//! want one before release, and the English is the reference.

/// A sentence about a call. The names are the member's, as the group lists
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phrase {
    /// A call rings. With a wake word, the callee can answer by saying it;
    /// without one (a ring to every member), only the Action button answers.
    CallFrom {
        caller: String,
        wake_word: Option<String>,
    },
    /// The call went unanswered. `None` when it rang every member, so nobody
    /// in particular was called.
    NoAnswer { name: Option<String> },
    /// The other side hung up during the call, or the audio stopped.
    Dropped { name: String },
}

/// Each language's sentences, in the order of the placeholders below.
/// English is first, and the fallback.
const TABLE: &[(&str, [&str; 5])] = &[
    (
        "en",
        [
            "Call from {caller}. Press Action or say {wake_word} to answer.",
            "Call from {caller}. Press Action to answer.",
            "{name} didn't answer.",
            "Nobody answered.",
            "{name} dropped the call.",
        ],
    ),
    (
        "cs",
        [
            "Hovor od {caller}. Stiskněte Action nebo řekněte {wake_word} pro přijetí.",
            "Hovor od {caller}. Pro přijetí stiskněte Action.",
            "Hovor na {name} nebyl přijat.",
            "Nikdo hovor nepřijal.",
            "Hovor s {name} se přerušil.",
        ],
    ),
    (
        "da",
        [
            "Opkald fra {caller}. Tryk på Action eller sig {wake_word} for at svare.",
            "Opkald fra {caller}. Tryk på Action for at svare.",
            "{name} svarede ikke.",
            "Ingen svarede.",
            "{name} afbrød opkaldet.",
        ],
    ),
    (
        "de",
        [
            "Anruf von {caller}. Drücke Action oder sage {wake_word}, um anzunehmen.",
            "Anruf von {caller}. Drücke Action, um anzunehmen.",
            "{name} hat den Anruf nicht angenommen.",
            "Niemand hat angenommen.",
            "{name} hat aufgelegt.",
        ],
    ),
    (
        "el",
        [
            "Κλήση από {caller}. Πάτησε Action ή πες {wake_word} για να απαντήσεις.",
            "Κλήση από {caller}. Πάτησε Action για να απαντήσεις.",
            "Η κλήση προς {name} δεν απαντήθηκε.",
            "Κανείς δεν απάντησε.",
            "Η κλήση με {name} διακόπηκε.",
        ],
    ),
    (
        "es",
        [
            "Llamada de {caller}. Pulsa Action o di {wake_word} para contestar.",
            "Llamada de {caller}. Pulsa Action para contestar.",
            "{name} no contestó.",
            "Nadie contestó.",
            "{name} colgó la llamada.",
        ],
    ),
    (
        "fi",
        [
            "Puhelu: {caller}. Paina Action tai sano {wake_word} vastataksesi.",
            "Puhelu: {caller}. Vastaa painamalla Action.",
            "{name} ei vastannut.",
            "Kukaan ei vastannut.",
            "{name} katkaisi puhelun.",
        ],
    ),
    (
        "fr",
        [
            "Appel de {caller}. Appuyez sur Action ou dites {wake_word} pour répondre.",
            "Appel de {caller}. Appuyez sur Action pour répondre.",
            "{name} n'a pas répondu.",
            "Personne n'a répondu.",
            "{name} a raccroché.",
        ],
    ),
    (
        "hu",
        [
            "Hívás: {caller}. A válaszoláshoz nyomja meg az Action gombot, vagy mondja: {wake_word}.",
            "Hívás: {caller}. A válaszoláshoz nyomja meg az Action gombot.",
            "{name} nem válaszolt.",
            "Senki sem válaszolt.",
            "{name} megszakította a hívást.",
        ],
    ),
    (
        "it",
        [
            "Chiamata da {caller}. Premi Action o di' {wake_word} per rispondere.",
            "Chiamata da {caller}. Premi Action per rispondere.",
            "{name} non ha risposto.",
            "Nessuno ha risposto.",
            "{name} ha interrotto la chiamata.",
        ],
    ),
    (
        "ja",
        [
            "{caller}からの着信です。Actionを押すか、{wake_word}と言って応答してください。",
            "{caller}からの着信です。Actionを押して応答してください。",
            "{name}は応答しませんでした。",
            "誰も応答しませんでした。",
            "{name}が通話を切りました。",
        ],
    ),
    (
        "ko",
        [
            "{caller}에게서 온 전화입니다. Action을 누르거나 {wake_word}라고 말해 받으세요.",
            "{caller}에게서 온 전화입니다. Action을 눌러 받으세요.",
            "{name}이(가) 응답하지 않았습니다.",
            "아무도 응답하지 않았습니다.",
            "{name}이(가) 전화를 끊었습니다.",
        ],
    ),
    (
        "nb",
        [
            "Anrop fra {caller}. Trykk Action eller si {wake_word} for å svare.",
            "Anrop fra {caller}. Trykk Action for å svare.",
            "{name} svarte ikke.",
            "Ingen svarte.",
            "{name} la på.",
        ],
    ),
    (
        "nl",
        [
            "Oproep van {caller}. Druk op Action of zeg {wake_word} om op te nemen.",
            "Oproep van {caller}. Druk op Action om op te nemen.",
            "{name} nam niet op.",
            "Niemand nam op.",
            "{name} heeft opgehangen.",
        ],
    ),
    (
        "nn",
        [
            "Samtale frå {caller}. Trykk Action eller seie {wake_word} for å svare.",
            "Samtale frå {caller}. Trykk Action for å svare.",
            "{name} svara ikkje.",
            "Ingen svara.",
            "{name} la på.",
        ],
    ),
    (
        "no",
        [
            "Anrop fra {caller}. Trykk Action eller si {wake_word} for å svare.",
            "Anrop fra {caller}. Trykk Action for å svare.",
            "{name} svarte ikke.",
            "Ingen svarte.",
            "{name} la på.",
        ],
    ),
    (
        "pl",
        [
            "Połączenie od: {caller}. Naciśnij Action lub powiedz {wake_word}, aby odebrać.",
            "Połączenie od: {caller}. Naciśnij Action, aby odebrać.",
            "Połączenie do {name} nie zostało odebrane.",
            "Nikt nie odebrał.",
            "Połączenie z {name} zostało przerwane.",
        ],
    ),
    (
        "pt",
        [
            "Chamada de {caller}. Prima Action ou diga {wake_word} para atender.",
            "Chamada de {caller}. Prima Action para atender.",
            "{name} não atendeu.",
            "Ninguém atendeu.",
            "{name} desligou.",
        ],
    ),
    (
        "ro",
        [
            "Apel de la {caller}. Apăsați Action sau spuneți {wake_word} ca să răspundeți.",
            "Apel de la {caller}. Apăsați Action ca să răspundeți.",
            "{name} nu a răspuns.",
            "Nimeni nu a răspuns.",
            "{name} a închis apelul.",
        ],
    ),
    (
        "ru",
        [
            "Звонок от {caller}. Нажмите Action или скажите «{wake_word}», чтобы ответить.",
            "Звонок от {caller}. Нажмите Action, чтобы ответить.",
            "На звонок {name} не ответили.",
            "Никто не ответил.",
            "Звонок с {name} прервался.",
        ],
    ),
    (
        "sk",
        [
            "Hovor od {caller}. Stlačte Action alebo povedzte {wake_word} na prijatie.",
            "Hovor od {caller}. Na prijatie stlačte Action.",
            "Hovor pre {name} nebol prijatý.",
            "Nikto hovor neprijal.",
            "Hovor s {name} sa prerušil.",
        ],
    ),
    (
        "sv",
        [
            "Samtal från {caller}. Tryck på Action eller säg {wake_word} för att svara.",
            "Samtal från {caller}. Tryck på Action för att svara.",
            "{name} svarade inte.",
            "Ingen svarade.",
            "{name} avslutade samtalet.",
        ],
    ),
    (
        "tr",
        [
            "{caller} arıyor. Yanıtlamak için Action'a basın veya {wake_word} deyin.",
            "{caller} arıyor. Yanıtlamak için Action'a basın.",
            "{name} yanıt vermedi.",
            "Kimse yanıt vermedi.",
            "{name} aramayı kapattı.",
        ],
    ),
    (
        "uk",
        [
            "Дзвінок від {caller}. Натисніть Action або скажіть «{wake_word}», щоб відповісти.",
            "Дзвінок від {caller}. Натисніть Action, щоб відповісти.",
            "На дзвінок {name} не відповіли.",
            "Ніхто не відповів.",
            "Дзвінок з {name} перервано.",
        ],
    ),
    (
        "zh",
        [
            "来自{caller}的来电。按 Action 或说“{wake_word}”接听。",
            "来自{caller}的来电。按 Action 接听。",
            "{name}未接听。",
            "没有人接听。",
            "{name}挂断了电话。",
        ],
    ),
];

/// The sentence for `phrase` in `language`, or in English when the language
/// has no table.
pub fn say(language: Option<&str>, phrase: &Phrase) -> String {
    let primary = language.map(pinna_assist::config::primary_language);
    let row = TABLE
        .iter()
        .find(|(tag, _)| primary.as_deref() == Some(*tag))
        .unwrap_or(&TABLE[0])
        .1;
    let (index, fills): (usize, Vec<(&str, &str)>) = match phrase {
        Phrase::CallFrom {
            caller,
            wake_word: Some(wake_word),
        } => (0, vec![("{caller}", caller), ("{wake_word}", wake_word)]),
        Phrase::CallFrom {
            caller,
            wake_word: None,
        } => (1, vec![("{caller}", caller)]),
        Phrase::NoAnswer { name: Some(name) } => (2, vec![("{name}", name)]),
        Phrase::NoAnswer { name: None } => (3, Vec::new()),
        Phrase::Dropped { name } => (4, vec![("{name}", name)]),
    };
    fills
        .into_iter()
        .fold(row[index].to_owned(), |text, (key, value)| {
            text.replace(key, value)
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn call_with_wake_word() -> Phrase {
        Phrase::CallFrom {
            caller: "Kitchen".into(),
            wake_word: Some("Alexa".into()),
        }
    }

    #[test]
    fn english_is_the_reference_and_the_fallback() {
        assert_eq!(
            say(None, &call_with_wake_word()),
            "Call from Kitchen. Press Action or say Alexa to answer."
        );
        assert_eq!(
            say(
                Some("xx"),
                &Phrase::CallFrom {
                    caller: "Kitchen".into(),
                    wake_word: None
                }
            ),
            "Call from Kitchen. Press Action to answer."
        );
        assert_eq!(
            say(None, &Phrase::NoAnswer { name: None }),
            "Nobody answered."
        );
        assert_eq!(
            say(
                None,
                &Phrase::NoAnswer {
                    name: Some("Kitchen".into())
                }
            ),
            "Kitchen didn't answer."
        );
        assert_eq!(
            say(
                None,
                &Phrase::Dropped {
                    name: "Kitchen".into()
                }
            ),
            "Kitchen dropped the call."
        );
    }

    #[test]
    fn a_language_gives_its_own_sentence_by_its_primary_tag() {
        assert_eq!(
            say(Some("de-DE"), &Phrase::NoAnswer { name: None }),
            "Niemand hat angenommen."
        );
        assert_eq!(
            say(
                Some("de"),
                &Phrase::Dropped {
                    name: "Kitchen".into()
                }
            ),
            "Kitchen hat aufgelegt."
        );
    }

    #[test]
    fn every_row_fills_each_placeholder_it_has_and_no_other() {
        let tags: BTreeSet<&str> = TABLE.iter().map(|(tag, _)| *tag).collect();
        assert_eq!(tags.len(), TABLE.len(), "each language once");
        for (tag, row) in TABLE {
            for (i, text) in row.iter().enumerate() {
                let (wants, others): (&[&str], &[&str]) = match i {
                    0 => (&["{caller}", "{wake_word}"], &["{name}"]),
                    1 => (&["{caller}"], &["{wake_word}", "{name}"]),
                    2 | 4 => (&["{name}"], &["{caller}", "{wake_word}"]),
                    _ => (&[], &["{caller}", "{wake_word}", "{name}"]),
                };
                assert!(wants.iter().all(|p| text.contains(p)), "{tag} {i}: {text}");
                assert!(
                    others.iter().all(|p| !text.contains(p)),
                    "{tag} {i}: {text}"
                );
            }
        }
    }
}
