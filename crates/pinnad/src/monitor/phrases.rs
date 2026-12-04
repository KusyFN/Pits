//! The sentences the baby monitor's listener says (ADR 0046): playing a
//! room, its link, its microphones. They come from a table in the same
//! languages as a group message's opening (ADR 0026), with English as the
//! fallback.
//!
//! The translations were written without a native speaker's check. They
//! want one before release, and the English is the reference.

/// A sentence about a room. The names are the member's, as the group lists
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phrase {
    /// The room starts.
    Playing { name: String },
    /// A resumed room works again after a restart.
    PlayingAgain { name: String },
    /// Someone turned the room's baby monitor off.
    TurnedOff { name: String },
    /// The link to the room is lost: the alarm.
    Lost { name: String },
    /// The room's baby monitor was turned off by a restart of pinnad.
    LostRestarted { name: String },
    /// The link works again after the alarm.
    Connected { name: String },
    /// The room's microphones were muted.
    MicsOff { name: String },
    /// The room's microphones are back on.
    MicsOn { name: String },
    /// A new room replaces the one that played.
    Instead { new: String, old: String },
}

/// Each language's sentences, in the order of the placeholders below.
/// English is first, and the fallback.
const TABLE: &[(&str, [&str; 9])] = &[
    (
        "en",
        [
            "Playing {name}",
            "Playing {name} again",
            "{name}'s baby monitor was turned off",
            "Lost the connection to {name}",
            "{name}'s baby monitor turned off after a restart",
            "Connected to {name} again",
            "{name}'s microphones are off",
            "{name}'s microphones are back on",
            "Playing {new} instead of {old}",
        ],
    ),
    (
        "cs",
        [
            "Přehrávám {name}",
            "Přehrávám {name} znovu",
            "Chůvička {name} byla vypnuta",
            "Spojení s {name} se ztratilo",
            "Chůvička {name} se po restartu vypnula",
            "Spojení s {name} je zase v pořádku",
            "Mikrofony {name} jsou vypnuté",
            "Mikrofony {name} jsou zase zapnuté",
            "Přehrávám {new} místo {old}",
        ],
    ),
    (
        "da",
        [
            "Afspiller {name}",
            "Afspiller {name} igen",
            "{name}s babyalarm blev slukket",
            "Mistede forbindelsen til {name}",
            "{name}s babyalarm slukkede efter en genstart",
            "Forbundet til {name} igen",
            "{name}s mikrofoner er slukket",
            "{name}s mikrofoner er tændt igen",
            "Afspiller {new} i stedet for {old}",
        ],
    ),
    (
        "de",
        [
            "Spielt {name} ab",
            "Spielt {name} wieder ab",
            "Das Babyphone von {name} wurde ausgeschaltet",
            "Verbindung zu {name} verloren",
            "Das Babyphone von {name} wurde nach einem Neustart ausgeschaltet",
            "Wieder mit {name} verbunden",
            "Die Mikrofone von {name} sind aus",
            "Die Mikrofone von {name} sind wieder an",
            "Spielt {new} statt {old} ab",
        ],
    ),
    (
        "el",
        [
            "Αναπαραγωγή {name}",
            "Αναπαραγωγή ξανά {name}",
            "Το μωρομόνιτορ του {name} απενεργοποιήθηκε",
            "Χάθηκε η σύνδεση με {name}",
            "Το μωρομόνιτορ του {name} απενεργοποιήθηκε μετά από επανεκκίνηση",
            "Συνδέθηκε ξανά με {name}",
            "Τα μικρόφωνα του {name} είναι κλειστά",
            "Τα μικρόφωνα του {name} είναι ξανά ανοιχτά",
            "Αναπαραγωγή {new} αντί για {old}",
        ],
    ),
    (
        "es",
        [
            "Reproduciendo {name}",
            "Reproduciendo {name} otra vez",
            "El vigilabebés de {name} se apagó",
            "Se perdió la conexión con {name}",
            "El vigilabebés de {name} se apagó tras un reinicio",
            "Conectado otra vez a {name}",
            "Los micrófonos de {name} están apagados",
            "Los micrófonos de {name} están encendidos otra vez",
            "Reproduciendo {new} en lugar de {old}",
        ],
    ),
    (
        "fi",
        [
            "Toistetaan {name}",
            "Toistetaan {name} uudelleen",
            "{name}n vauvavahti sammutettiin",
            "Yhteys {name}een katkesi",
            "{name}n vauvavahti sammui uudelleenkäynnistyksen jälkeen",
            "Yhteys {name}een on taas kunnossa",
            "{name}n mikrofonit ovat pois päältä",
            "{name}n mikrofonit ovat taas päällä",
            "Toistetaan {new} {old}n sijaan",
        ],
    ),
    (
        "fr",
        [
            "Lecture de {name}",
            "Reprise de la lecture de {name}",
            "Le babyphone de {name} a été éteint",
            "Connexion perdue avec {name}",
            "Le babyphone de {name} s'est éteint après un redémarrage",
            "Reconnecté à {name}",
            "Les micros de {name} sont coupés",
            "Les micros de {name} sont de nouveau allumés",
            "Lecture de {new} au lieu de {old}",
        ],
    ),
    (
        "hu",
        [
            "{name} lejátszása",
            "{name} lejátszása újra",
            "{name} bébiőrzője ki lett kapcsolva",
            "Megszakadt a kapcsolat ezzel: {name}",
            "{name} bébiőrzője újraindítás után kikapcsolt",
            "Ismét kapcsolódva: {name}",
            "{name} mikrofonjai ki vannak kapcsolva",
            "{name} mikrofonjai újra be vannak kapcsolva",
            "{new} lejátszása {old} helyett",
        ],
    ),
    (
        "it",
        [
            "Riproduzione di {name}",
            "Riproduzione di {name} di nuovo",
            "Il baby monitor di {name} è stato spento",
            "Connessione con {name} persa",
            "Il baby monitor di {name} si è spento dopo un riavvio",
            "Di nuovo connesso a {name}",
            "I microfoni di {name} sono spenti",
            "I microfoni di {name} sono di nuovo accesi",
            "Riproduzione di {new} invece di {old}",
        ],
    ),
    (
        "ja",
        [
            "{name}を再生します",
            "{name}を再び再生します",
            "{name}のベビーモニターがオフになりました",
            "{name}との接続が切れました",
            "{name}のベビーモニターは再起動後にオフになりました",
            "{name}との接続が戻りました",
            "{name}のマイクはオフです",
            "{name}のマイクはまたオンになりました",
            "{old}の代わりに{new}を再生します",
        ],
    ),
    (
        "ko",
        [
            "{name} 재생 중",
            "{name} 다시 재생 중",
            "{name}의 아기 모니터가 꺼졌습니다",
            "{name}과의 연결이 끊겼습니다",
            "{name}의 아기 모니터가 재시작 후 꺼졌습니다",
            "{name}과 다시 연결되었습니다",
            "{name}의 마이크가 꺼져 있습니다",
            "{name}의 마이크가 다시 켜졌습니다",
            "{old} 대신 {new} 재생 중",
        ],
    ),
    (
        "nb",
        [
            "Spiller av {name}",
            "Spiller av {name} igjen",
            "Babyovervåkingen i {name} ble slått av",
            "Mistet forbindelsen til {name}",
            "Babyovervåkingen i {name} ble slått av etter en omstart",
            "Koblet til {name} igjen",
            "Mikrofonene i {name} er av",
            "Mikrofonene i {name} er på igjen",
            "Spiller av {new} i stedet for {old}",
        ],
    ),
    (
        "nl",
        [
            "{name} wordt afgespeeld",
            "{name} wordt opnieuw afgespeeld",
            "De babyfoon van {name} is uitgezet",
            "De verbinding met {name} is verbroken",
            "De babyfoon van {name} is na een herstart uitgezet",
            "Weer verbonden met {name}",
            "De microfoons van {name} staan uit",
            "De microfoons van {name} staan weer aan",
            "{new} wordt afgespeeld in plaats van {old}",
        ],
    ),
    (
        "nn",
        [
            "Spelar av {name}",
            "Spelar av {name} att",
            "Babyovervakinga i {name} vart slått av",
            "Mista sambandet med {name}",
            "Babyovervakinga i {name} slo seg av etter ein omstart",
            "Kopla til {name} att",
            "Mikrofonane i {name} er av",
            "Mikrofonane i {name} er på att",
            "Spelar av {new} i staden for {old}",
        ],
    ),
    (
        "no",
        [
            "Spiller av {name}",
            "Spiller av {name} igjen",
            "Babyovervåkingen i {name} ble slått av",
            "Mistet forbindelsen til {name}",
            "Babyovervåkingen i {name} ble slått av etter en omstart",
            "Koblet til {name} igjen",
            "Mikrofonene i {name} er av",
            "Mikrofonene i {name} er på igjen",
            "Spiller av {new} i stedet for {old}",
        ],
    ),
    (
        "pl",
        [
            "Odtwarzanie: {name}",
            "Odtwarzanie znowu: {name}",
            "Niania elektroniczna w {name} została wyłączona",
            "Utracono połączenie z {name}",
            "Niania elektroniczna w {name} wyłączyła się po restarcie",
            "Znowu połączono z {name}",
            "Mikrofony w {name} są wyłączone",
            "Mikrofony w {name} są znowu włączone",
            "Odtwarzanie {new} zamiast {old}",
        ],
    ),
    (
        "pt",
        [
            "A reproduzir {name}",
            "A reproduzir {name} de novo",
            "O babyphone de {name} foi desligado",
            "Perdeu-se a ligação a {name}",
            "O babyphone de {name} desligou-se depois de um reinício",
            "Ligado de novo a {name}",
            "Os microfones de {name} estão desligados",
            "Os microfones de {name} estão ligados de novo",
            "A reproduzir {new} em vez de {old}",
        ],
    ),
    (
        "ro",
        [
            "Redau {name}",
            "Redau din nou {name}",
            "Monitorul pentru bebeluși din {name} a fost oprit",
            "Conexiunea cu {name} s-a pierdut",
            "Monitorul pentru bebeluși din {name} s-a oprit după o repornire",
            "Conectat din nou la {name}",
            "Microfoanele din {name} sunt oprite",
            "Microfoanele din {name} sunt din nou pornite",
            "Redau {new} în loc de {old}",
        ],
    ),
    (
        "ru",
        [
            "Воспроизведение: {name}",
            "Воспроизведение снова: {name}",
            "Радионяня {name} выключена",
            "Связь с {name} потеряна",
            "Радионяня {name} выключилась после перезапуска",
            "Снова связь с {name}",
            "Микрофоны {name} выключены",
            "Микрофоны {name} снова включены",
            "Воспроизведение {new} вместо {old}",
        ],
    ),
    (
        "sk",
        [
            "Prehráva sa {name}",
            "Prehráva sa znova {name}",
            "Detská pestúnka {name} bola vypnutá",
            "Spojenie s {name} sa stratilo",
            "Detská pestúnka {name} sa vypla po reštarte",
            "Opäť pripojené k {name}",
            "Mikrofóny v {name} sú vypnuté",
            "Mikrofóny v {name} sú opäť zapnuté",
            "Prehráva sa {new} namiesto {old}",
        ],
    ),
    (
        "sv",
        [
            "Spelar upp {name}",
            "Spelar upp {name} igen",
            "Babyvakten i {name} stängdes av",
            "Tappade anslutningen till {name}",
            "Babyvakten i {name} stängdes av efter en omstart",
            "Ansluten till {name} igen",
            "Mikrofonerna i {name} är av",
            "Mikrofonerna i {name} är på igen",
            "Spelar upp {new} i stället för {old}",
        ],
    ),
    (
        "tr",
        [
            "{name} çalınıyor",
            "{name} yeniden çalınıyor",
            "{name} bebek telsizi kapatıldı",
            "{name} ile bağlantı koptu",
            "{name} bebek telsizi yeniden başlatmadan sonra kapandı",
            "{name} ile yeniden bağlandı",
            "{name} mikrofonları kapalı",
            "{name} mikrofonları yeniden açık",
            "{old} yerine {new} çalınıyor",
        ],
    ),
    (
        "uk",
        [
            "Відтворення: {name}",
            "Відтворення знову: {name}",
            "Радіоняню {name} вимкнено",
            "Зв'язок з {name} втрачено",
            "Радіоняня {name} вимкнулася після перезапуску",
            "Знову з'єднано з {name}",
            "Мікрофони {name} вимкнені",
            "Мікрофони {name} знову увімкнені",
            "Відтворення {new} замість {old}",
        ],
    ),
    (
        "zh",
        [
            "正在播放{name}",
            "再次播放{name}",
            "{name}的婴儿监护已关闭",
            "与{name}的连接已断开",
            "{name}的婴儿监护在重启后关闭了",
            "已重新连接{name}",
            "{name}的麦克风已关闭",
            "{name}的麦克风已重新开启",
            "正在播放{new}，而不是{old}",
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
        Phrase::Playing { name } => (0, vec![("{name}", name)]),
        Phrase::PlayingAgain { name } => (1, vec![("{name}", name)]),
        Phrase::TurnedOff { name } => (2, vec![("{name}", name)]),
        Phrase::Lost { name } => (3, vec![("{name}", name)]),
        Phrase::LostRestarted { name } => (4, vec![("{name}", name)]),
        Phrase::Connected { name } => (5, vec![("{name}", name)]),
        Phrase::MicsOff { name } => (6, vec![("{name}", name)]),
        Phrase::MicsOn { name } => (7, vec![("{name}", name)]),
        Phrase::Instead { new, old } => (8, vec![("{new}", new), ("{old}", old)]),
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

    fn playing() -> Phrase {
        Phrase::Playing {
            name: "Nursery".into(),
        }
    }

    #[test]
    fn english_is_the_reference_and_the_fallback() {
        assert_eq!(say(None, &playing()), "Playing Nursery");
        assert_eq!(say(Some("xx"), &playing()), "Playing Nursery");
        assert_eq!(
            say(
                None,
                &Phrase::Instead {
                    new: "Nursery".into(),
                    old: "Kitchen".into()
                }
            ),
            "Playing Nursery instead of Kitchen"
        );
        assert_eq!(
            say(
                None,
                &Phrase::TurnedOff {
                    name: "Nursery".into()
                }
            ),
            "Nursery's baby monitor was turned off"
        );
    }

    #[test]
    fn a_language_gives_its_own_sentence_by_its_primary_tag() {
        assert_eq!(say(Some("de-DE"), &playing()), "Spielt Nursery ab");
        assert_eq!(say(Some("de"), &playing()), "Spielt Nursery ab");
    }

    #[test]
    fn every_row_fills_each_placeholder_it_has_and_no_other() {
        let tags: BTreeSet<&str> = TABLE.iter().map(|(tag, _)| *tag).collect();
        assert_eq!(tags.len(), TABLE.len(), "each language once");
        for (tag, row) in TABLE {
            for (i, text) in row.iter().enumerate() {
                let (wants, others): (&[&str], &[&str]) = match i {
                    8 => (&["{new}", "{old}"], &["{name}"]),
                    _ => (&["{name}"], &["{new}", "{old}"]),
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
