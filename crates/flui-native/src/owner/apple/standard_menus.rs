//! The standard menus of a macOS application, as data (ADR-0535 §1, §2, §7).
//!
//! Names no AppKit type: `macos/menu_bar.rs` builds `NSMenu`s of it, and its rules are
//! tested without a Mac.

use flui_platform::input::keyboard::Code;
use flui_platform::menu::BarPlace;
use flui_platform::text::store::EditCommand;

use super::key_route::Chord;

/// One entry of the Edit menu, which presses its key in the window's content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditEntry {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl EditEntry {
    const ALL: [Self; 6] = [
        Self::Undo,
        Self::Redo,
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::SelectAll,
    ];

    /// The action AppKit sends for it.
    pub(crate) const fn selector(self) -> &'static str {
        match self {
            Self::Undo => "undo:",
            Self::Redo => "redo:",
            Self::Cut => "cut:",
            Self::Copy => "copy:",
            Self::Paste => "paste:",
            Self::SelectAll => "selectAll:",
        }
    }

    /// The entry that sends `selector`.
    pub(crate) fn of(selector: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|entry| entry.selector() == selector)
    }

    /// Its letter, where the letter is on a US keyboard, and whether Shift is held.
    const fn letter(self) -> (&'static str, Code, bool) {
        match self {
            Self::Undo => ("z", Code::KeyZ, false),
            Self::Redo => ("z", Code::KeyZ, true),
            Self::Cut => ("x", Code::KeyX, false),
            Self::Copy => ("c", Code::KeyC, false),
            Self::Paste => ("v", Code::KeyV, false),
            Self::SelectAll => ("a", Code::KeyA, false),
        }
    }

    /// The key it presses.
    pub(crate) fn chord(self) -> Chord {
        let (letter, _, shift) = self.letter();
        Chord::command(letter, shift)
    }

    /// Where that key is.
    pub(crate) const fn code(self) -> Code {
        self.letter().1
    }

    /// What a text field is asked about it; `None` where the question has no word for
    /// it, and the entry stays enabled.
    pub(crate) const fn command(self) -> Option<EditCommand> {
        match self {
            Self::Undo | Self::Redo => None,
            Self::Cut => Some(EditCommand::Cut),
            Self::Copy => Some(EditCommand::Copy),
            Self::Paste => Some(EditCommand::Paste),
            Self::SelectAll => Some(EditCommand::SelectAll),
        }
    }
}

/// The modifiers of an entry's key, beside Command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Beside {
    Nothing,
    Shift,
    Option,
    Control,
}

/// What AppKit is told a menu is, which it then fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuRole {
    Windows,
    Help,
}

/// One row of a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Separator,
    /// `title`, where `{}` is the application's name, sends `selector` along the
    /// responder chain; its key, where it has one, is Command with a letter.
    Entry {
        title: &'static str,
        selector: &'static str,
        key: Option<(&'static str, Beside)>,
    },
    /// The Services menu, empty until AppKit fills it.
    Services(&'static str),
}

/// One menu of the bar.
#[derive(Clone, Debug)]
pub(crate) struct Column {
    pub(crate) title: &'static str,
    /// Where an application's entries of this menu go; `None` for the menu of
    /// the application itself.
    pub(crate) place: Option<BarPlace>,
    pub(crate) named: Option<MenuRole>,
    pub(crate) rows: Vec<Row>,
}

/// The words of the menus in one language, as macOS writes them; `{}` stands for the
/// application's name.
#[derive(Debug)]
struct Labels {
    language: &'static str,
    about: &'static str,
    services: &'static str,
    hide: &'static str,
    hide_others: &'static str,
    show_all: &'static str,
    quit: &'static str,
    file: &'static str,
    close: &'static str,
    edit: &'static str,
    undo: &'static str,
    redo: &'static str,
    cut: &'static str,
    copy: &'static str,
    paste: &'static str,
    select_all: &'static str,
    view: &'static str,
    enter_full_screen: &'static str,
    window: &'static str,
    minimize: &'static str,
    zoom: &'static str,
    bring_all_to_front: &'static str,
    help: &'static str,
}

/// English is the first, and stands in for a language the table lacks.
const LABELS: &[Labels] = &[
    Labels {
        language: "en",
        about: "About {}",
        services: "Services",
        hide: "Hide {}",
        hide_others: "Hide Others",
        show_all: "Show All",
        quit: "Quit {}",
        file: "File",
        close: "Close",
        edit: "Edit",
        undo: "Undo",
        redo: "Redo",
        cut: "Cut",
        copy: "Copy",
        paste: "Paste",
        select_all: "Select All",
        view: "View",
        enter_full_screen: "Enter Full Screen",
        window: "Window",
        minimize: "Minimize",
        zoom: "Zoom",
        bring_all_to_front: "Bring All to Front",
        help: "Help",
    },
    Labels {
        language: "de",
        about: "Über {}",
        services: "Dienste",
        hide: "{} ausblenden",
        hide_others: "Andere ausblenden",
        show_all: "Alle einblenden",
        quit: "{} beenden",
        file: "Ablage",
        close: "Schließen",
        edit: "Bearbeiten",
        undo: "Widerrufen",
        redo: "Wiederholen",
        cut: "Ausschneiden",
        copy: "Kopieren",
        paste: "Einsetzen",
        select_all: "Alles auswählen",
        view: "Darstellung",
        enter_full_screen: "Vollbildmodus",
        window: "Fenster",
        minimize: "Im Dock ablegen",
        zoom: "Zoomen",
        bring_all_to_front: "Alle nach vorne bringen",
        help: "Hilfe",
    },
    Labels {
        language: "es",
        about: "Acerca de {}",
        services: "Servicios",
        hide: "Ocultar {}",
        hide_others: "Ocultar otros",
        show_all: "Mostrar todo",
        quit: "Salir de {}",
        file: "Archivo",
        close: "Cerrar",
        edit: "Edición",
        undo: "Deshacer",
        redo: "Rehacer",
        cut: "Cortar",
        copy: "Copiar",
        paste: "Pegar",
        select_all: "Seleccionar todo",
        view: "Visualización",
        enter_full_screen: "Usar pantalla completa",
        window: "Ventana",
        minimize: "Minimizar",
        zoom: "Zoom",
        bring_all_to_front: "Traer todo al frente",
        help: "Ayuda",
    },
    Labels {
        language: "fr",
        about: "À propos de {}",
        services: "Services",
        hide: "Masquer {}",
        hide_others: "Masquer les autres",
        show_all: "Tout afficher",
        quit: "Quitter {}",
        file: "Fichier",
        close: "Fermer",
        edit: "Édition",
        undo: "Annuler",
        redo: "Rétablir",
        cut: "Couper",
        copy: "Copier",
        paste: "Coller",
        select_all: "Tout sélectionner",
        view: "Présentation",
        enter_full_screen: "Activer le mode plein écran",
        window: "Fenêtre",
        minimize: "Placer dans le Dock",
        zoom: "Réduire/agrandir",
        bring_all_to_front: "Tout ramener au premier plan",
        help: "Aide",
    },
    Labels {
        language: "it",
        about: "Informazioni su {}",
        services: "Servizi",
        hide: "Nascondi {}",
        hide_others: "Nascondi altre",
        show_all: "Mostra tutte",
        quit: "Esci da {}",
        file: "File",
        close: "Chiudi",
        edit: "Modifica",
        undo: "Annulla",
        redo: "Ripristina",
        cut: "Taglia",
        copy: "Copia",
        paste: "Incolla",
        select_all: "Seleziona tutto",
        view: "Vista",
        enter_full_screen: "Attiva modalità a tutto schermo",
        window: "Finestra",
        minimize: "Contrai",
        zoom: "Ridimensiona",
        bring_all_to_front: "Porta tutto in primo piano",
        help: "Aiuto",
    },
    Labels {
        language: "ja",
        about: "{}について",
        services: "サービス",
        hide: "{}を非表示",
        hide_others: "ほかを非表示",
        show_all: "すべてを表示",
        quit: "{}を終了",
        file: "ファイル",
        close: "閉じる",
        edit: "編集",
        undo: "取り消す",
        redo: "やり直す",
        cut: "カット",
        copy: "コピー",
        paste: "ペースト",
        select_all: "すべてを選択",
        view: "表示",
        enter_full_screen: "フルスクリーンにする",
        window: "ウインドウ",
        minimize: "しまう",
        zoom: "拡大／縮小",
        bring_all_to_front: "すべてを手前に移動",
        help: "ヘルプ",
    },
    Labels {
        language: "ko",
        about: "{}에 관하여",
        services: "서비스",
        hide: "{} 가리기",
        hide_others: "기타 가리기",
        show_all: "모두 보기",
        quit: "{} 종료",
        file: "파일",
        close: "닫기",
        edit: "편집",
        undo: "실행 취소",
        redo: "실행 복귀",
        cut: "잘라내기",
        copy: "복사하기",
        paste: "붙여넣기",
        select_all: "모두 선택",
        view: "보기",
        enter_full_screen: "전체 화면 시작",
        window: "윈도우",
        minimize: "최소화",
        zoom: "확대/축소",
        bring_all_to_front: "모두 앞으로 가져오기",
        help: "도움말",
    },
    Labels {
        language: "nl",
        about: "Over {}",
        services: "Voorzieningen",
        hide: "Verberg {}",
        hide_others: "Verberg andere",
        show_all: "Toon alles",
        quit: "Stop {}",
        file: "Archief",
        close: "Sluit",
        edit: "Wijzig",
        undo: "Herstel",
        redo: "Opnieuw",
        cut: "Knip",
        copy: "Kopieer",
        paste: "Plak",
        select_all: "Selecteer alles",
        view: "Weergave",
        enter_full_screen: "Schakel schermvullende weergave in",
        window: "Venster",
        minimize: "Minimaliseer",
        zoom: "Zoom",
        bring_all_to_front: "Breng alles naar voren",
        help: "Help",
    },
    Labels {
        language: "pl",
        about: "O programie {}",
        services: "Usługi",
        hide: "Ukryj {}",
        hide_others: "Ukryj pozostałe",
        show_all: "Pokaż wszystko",
        quit: "Zakończ {}",
        file: "Plik",
        close: "Zamknij",
        edit: "Edycja",
        undo: "Cofnij",
        redo: "Przywróć",
        cut: "Wytnij",
        copy: "Kopiuj",
        paste: "Wklej",
        select_all: "Zaznacz wszystko",
        view: "Widok",
        enter_full_screen: "Włącz pełny ekran",
        window: "Okno",
        minimize: "Minimalizuj",
        zoom: "Zoom",
        bring_all_to_front: "Umieść wszystko na wierzchu",
        help: "Pomoc",
    },
    Labels {
        language: "pt-BR",
        about: "Sobre o {}",
        services: "Serviços",
        hide: "Ocultar {}",
        hide_others: "Ocultar Outros",
        show_all: "Mostrar Tudo",
        quit: "Encerrar {}",
        file: "Arquivo",
        close: "Fechar",
        edit: "Editar",
        undo: "Desfazer",
        redo: "Refazer",
        cut: "Cortar",
        copy: "Copiar",
        paste: "Colar",
        select_all: "Selecionar Tudo",
        view: "Visualizar",
        enter_full_screen: "Usar Tela Cheia",
        window: "Janela",
        minimize: "Minimizar",
        zoom: "Zoom",
        bring_all_to_front: "Trazer Tudo para a Frente",
        help: "Ajuda",
    },
    Labels {
        language: "pt-PT",
        about: "Acerca de {}",
        services: "Serviços",
        hide: "Ocultar {}",
        hide_others: "Ocultar outros",
        show_all: "Mostrar tudo",
        quit: "Terminar {}",
        file: "Ficheiro",
        close: "Fechar",
        edit: "Editar",
        undo: "Desfazer",
        redo: "Refazer",
        cut: "Cortar",
        copy: "Copiar",
        paste: "Colar",
        select_all: "Selecionar tudo",
        view: "Visualização",
        enter_full_screen: "Entrar em ecrã completo",
        window: "Janela",
        minimize: "Minimizar",
        zoom: "Zoom",
        bring_all_to_front: "Trazer tudo para a frente",
        help: "Ajuda",
    },
    Labels {
        language: "ru",
        about: "О приложении «{}»",
        services: "Службы",
        hide: "Скрыть {}",
        hide_others: "Скрыть остальные",
        show_all: "Показать все",
        quit: "Завершить {}",
        file: "Файл",
        close: "Закрыть",
        edit: "Правка",
        undo: "Отменить",
        redo: "Повторить",
        cut: "Вырезать",
        copy: "Скопировать",
        paste: "Вставить",
        select_all: "Выбрать все",
        view: "Вид",
        enter_full_screen: "Перейти в полноэкранный режим",
        window: "Окно",
        minimize: "Убрать в Dock",
        zoom: "Изменить масштаб",
        bring_all_to_front: "Все окна на передний план",
        help: "Справка",
    },
    Labels {
        language: "uk",
        about: "Про програму «{}»",
        services: "Служби",
        hide: "Сховати {}",
        hide_others: "Сховати інші",
        show_all: "Показати всі",
        quit: "Завершити {}",
        file: "Файл",
        close: "Закрити",
        edit: "Редагування",
        undo: "Скасувати",
        redo: "Повторити",
        cut: "Вирізати",
        copy: "Копіювати",
        paste: "Вставити",
        select_all: "Вибрати все",
        view: "Перегляд",
        enter_full_screen: "Увімкнути повноекранний режим",
        window: "Вікно",
        minimize: "Згорнути",
        zoom: "Масштабувати",
        bring_all_to_front: "Усі вікна на передній план",
        help: "Довідка",
    },
    Labels {
        language: "zh-Hans",
        about: "关于{}",
        services: "服务",
        hide: "隐藏{}",
        hide_others: "隐藏其他",
        show_all: "全部显示",
        quit: "退出{}",
        file: "文件",
        close: "关闭",
        edit: "编辑",
        undo: "撤销",
        redo: "重做",
        cut: "剪切",
        copy: "拷贝",
        paste: "粘贴",
        select_all: "全选",
        view: "显示",
        enter_full_screen: "进入全屏幕",
        window: "窗口",
        minimize: "最小化",
        zoom: "缩放",
        bring_all_to_front: "前置全部窗口",
        help: "帮助",
    },
    Labels {
        language: "zh-Hant",
        about: "關於{}",
        services: "服務",
        hide: "隱藏{}",
        hide_others: "隱藏其他",
        show_all: "顯示全部",
        quit: "結束{}",
        file: "檔案",
        close: "關閉",
        edit: "編輯",
        undo: "還原",
        redo: "重做",
        cut: "剪下",
        copy: "拷貝",
        paste: "貼上",
        select_all: "全選",
        view: "顯示方式",
        enter_full_screen: "進入全螢幕",
        window: "視窗",
        minimize: "縮到最小",
        zoom: "縮放",
        bring_all_to_front: "將此程式所有視窗移至最前",
        help: "輔助說明",
    },
];

impl Labels {
    /// The words for the language tag `tag`.
    fn for_tag(tag: &str) -> &'static Self {
        let mut parts = tag.split(['-', '_']);
        let language = parts.next().unwrap_or_default();
        // A script or a region that has words of its own.
        let mut has_one_of =
            |of: &[&str]| parts.any(|part| of.iter().any(|one| part.eq_ignore_ascii_case(one)));
        let wanted = match language.to_ascii_lowercase().as_str() {
            "zh" if has_one_of(&["hant", "tw", "hk", "mo"]) => "zh-Hant",
            "zh" => "zh-Hans",
            // As written in Portugal, and in Africa after it.
            "pt" if has_one_of(&["pt", "ao", "mz"]) => "pt-PT",
            "pt" => "pt-BR",
            _ => language,
        };
        LABELS
            .iter()
            .find(|labels| labels.language.eq_ignore_ascii_case(wanted))
            .unwrap_or(&LABELS[0])
    }
}

/// The menus of the bar, from left to right, in the language `tag`.
pub(crate) fn columns(tag: &str) -> [Column; 6] {
    let labels = Labels::for_tag(tag);
    let entry = |title, selector, key| Row::Entry {
        title,
        selector,
        key,
    };
    let plain = |letter| Some((letter, Beside::Nothing));
    let edit = |title, edit: EditEntry| {
        let (letter, _, shift) = edit.letter();
        let beside = if shift {
            Beside::Shift
        } else {
            Beside::Nothing
        };
        entry(title, edit.selector(), Some((letter, beside)))
    };
    [
        Column {
            // AppKit writes the application's name over it.
            title: "",
            place: None,
            named: None,
            rows: vec![
                entry(labels.about, "orderFrontStandardAboutPanel:", None),
                Row::Separator,
                Row::Services(labels.services),
                Row::Separator,
                entry(labels.hide, "hide:", plain("h")),
                entry(
                    labels.hide_others,
                    "hideOtherApplications:",
                    Some(("h", Beside::Option)),
                ),
                entry(labels.show_all, "unhideAllApplications:", None),
                Row::Separator,
                entry(labels.quit, "terminate:", plain("q")),
            ],
        },
        Column {
            title: labels.file,
            place: Some(BarPlace::File),
            named: None,
            rows: vec![entry(labels.close, "performClose:", plain("w"))],
        },
        Column {
            title: labels.edit,
            place: Some(BarPlace::Edit),
            named: None,
            rows: vec![
                edit(labels.undo, EditEntry::Undo),
                edit(labels.redo, EditEntry::Redo),
                Row::Separator,
                edit(labels.cut, EditEntry::Cut),
                edit(labels.copy, EditEntry::Copy),
                edit(labels.paste, EditEntry::Paste),
                edit(labels.select_all, EditEntry::SelectAll),
            ],
        },
        Column {
            title: labels.view,
            place: Some(BarPlace::View),
            named: None,
            rows: vec![entry(
                labels.enter_full_screen,
                "toggleFullScreen:",
                Some(("f", Beside::Control)),
            )],
        },
        Column {
            title: labels.window,
            place: Some(BarPlace::Window),
            named: Some(MenuRole::Windows),
            rows: vec![
                entry(labels.minimize, "performMiniaturize:", plain("m")),
                entry(labels.zoom, "performZoom:", None),
                Row::Separator,
                entry(labels.bring_all_to_front, "arrangeInFront:", None),
            ],
        },
        Column {
            title: labels.help,
            place: Some(BarPlace::Help),
            named: Some(MenuRole::Help),
            rows: Vec::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn quit(tag: &str) -> &'static str {
        match columns(tag)[0].rows.last() {
            Some(Row::Entry { title, .. }) => title,
            other => panic!("Quit is last: {other:?}"),
        }
    }

    #[test]
    fn a_language_tag_finds_its_words() {
        for (tag, title) in [
            ("en", "Quit {}"),
            ("ru", "Завершить {}"),
            ("ru-RU", "Завершить {}"),
            ("pt-BR", "Encerrar {}"),
            ("pt", "Encerrar {}"),
            ("pt-PT", "Terminar {}"),
            ("zh-Hans-CN", "退出{}"),
            ("zh_CN", "退出{}"),
            ("zh-Hant", "結束{}"),
            ("zh-HK", "結束{}"),
            ("tlh", "Quit {}"),
            ("", "Quit {}"),
        ] {
            assert_eq!(quit(tag), title, "{tag}");
        }
    }

    /// Two entries under one key would leave the second without one; a title without
    /// the place of the name, or with an unexpected one, reads wrong.
    #[test]
    fn each_language_has_the_same_bar() {
        for labels in LABELS {
            let mut keys = BTreeSet::new();
            let mut named = Vec::new();
            for (index, column) in columns(labels.language).into_iter().enumerate() {
                // AppKit titles the first with the name of the application.
                assert_eq!(column.title.is_empty(), index == 0, "{}", labels.language);
                named.extend(column.named);
                for row in column.rows {
                    let Row::Entry {
                        title,
                        selector,
                        key,
                    } = row
                    else {
                        continue;
                    };
                    let names_the_application = matches!(
                        selector,
                        "orderFrontStandardAboutPanel:" | "hide:" | "terminate:"
                    );
                    assert_eq!(
                        title.matches("{}").count(),
                        usize::from(names_the_application),
                        "{}: {title}",
                        labels.language
                    );
                    if let Some((letter, beside)) = key {
                        assert!(
                            keys.insert((letter, format!("{beside:?}"))),
                            "{}: {letter} twice",
                            labels.language
                        );
                    }
                }
            }
            assert_eq!(keys.len(), 12, "{}", labels.language);
            assert_eq!(
                named,
                [MenuRole::Windows, MenuRole::Help],
                "{}",
                labels.language
            );
        }
    }

    #[test]
    fn an_edit_entry_is_found_by_what_appkit_sends() {
        for entry in EditEntry::ALL {
            assert_eq!(EditEntry::of(entry.selector()), Some(entry));
            let letter = entry.letter().0.to_uppercase();
            assert_eq!(format!("{:?}", entry.code()), format!("Key{letter}"));
        }
        assert_eq!(EditEntry::Undo.command(), None);
        assert_eq!(EditEntry::Paste.command(), Some(EditCommand::Paste));
        assert_eq!(EditEntry::of("terminate:"), None);
        assert_ne!(EditEntry::Undo.chord(), EditEntry::Redo.chord());
    }
}
