# testing-platform: задачи

- **Статус:** утверждено владельцем 2026-11-24. Сделано: ADR-0400, эта спека, TP1, TP2, TP5; TP3: ядро (на `main`, #3189), шаблоны `flui-cli` и часть перехода (`facade_smoke`, `dialogs`, `self_rescheduling_local_post_frame`, книга, `agent_workflow` без чтений дерева рендера, раунды плато `perf.rs` у `flui-widgets` и `flui-material`); TP4: первый срез (`Frame` и типизированные чтения, `Gesture` и `perform`, `Headless<Unobserved>` и `measure`, понижение плана в строки `HostInput` и `perform` у `Unobserved`, `WindowSpec` и `fixture::Constrain`, `scenarios!` с `each`, `Tester::replace_root`, `Tester::platform`, уровень заголовка, `selected` у узла любой роли и действие `show_context_menu` у `Node` (протокол 0.37), пометка устаревшими четырёх методов `LaidOut`, у которых замена построена; на них перешли модуль `render_tree` в `agent_workflow` и фикстура `facade_extensions`, кроме одного теста, число элементов и объектов рендера окна у `Frame`, на котором `control_cost` считает их вместо `lay_out`, жест трекпада и колёсико с точностью и фазой у `Gesture` (протокол 0.40), `HeldPointer`, `Tester::semantics_action`, `set_value` и `audit`) и пилот на `flui-cupertino` (60 из 60 тестов и цель `perf`; E1: 1,02×; E2, E3 и E7 сняты); TP6: кнопки и элементы выбора `flui-material`; TP7: поверхности и чернила, списки, поля ввода, тема, прогресс и значки `flui-material` (кроме тестов, названных в его состоянии); TP8: навигация, диалоги, приложение и каркас `flui-material` (кроме тестов, названных в его состоянии); TP9: раскладка `flui-widgets` (кроме тестов, названных в его состоянии); TP10: начато (`text.rs`, `toolbar_items.rs`, `text_field_widget.rs`, `selection_area_controller.rs`; частично `editable_text_handles.rs`, `editable_text.rs`, `selection_area_input.rs`, `selection_area_handles.rs`, `selection_area_menu.rs`, `selection_menu.rs`, `context_menu_area.rs`; `selection_area.rs` остаётся на старой форме). TP11: начато (`lazy_grid.rs`, `scrollbar.rs`; частично `page_view.rs`, `page_view_events.rs`, `sliver_persistent_header.rs`, `animated_list.rs`, `lazy_list.rs`, `carousel.rs`, `nested_scroll.rs`, `refresh_indicator.rs`, `scroll.rs`). Следующая: остаток TP10 (редактирование `flui-widgets`) и остаток TP11, затем остаток TP4 (пометка остальных старых форм по мере постройки их замены; кучу `control_cost` мерит на голом `HeadlessHost`, а перенос на тестер поднимает `text_bytes` у `raw_button_over_text` и ждёт решения владельца), затем остаток перехода TP3 (`acceptance_app/testing.rs`, `tests/tester.rs`).
- **Дизайн:** [design.md](design.md); требования: [requirements.md](requirements.md); решение:
  [ADR-0400](../../../adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
- **База:** `main` @ `aa45aa8`. Числа сняты поиском по именам; перед правкой сверить.
- **Имена:** методы и глаголы `Tester` здесь записаны так, как их решает
  [ADR-0403](../../../adr/ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  (`element.scroll_until_visible`, `audit.accessibility`, `Tester::snapshot`, `type_text`); `settle`
  и `wait_settled` остаются за ADR-0400. Код носит эти имена с протокола 0.43.

## Правила исполнения

- Задача = ветка = PR, проверки по `AGENTS.md`: «Checking a change», «Before each push»,
  «Before a merge».
- Каждый PR правит документы, которые он меняет: `docs/testing.md`,
  `crates/flui-testing/ARCHITECTURE.md`, `crates/flui-testing/README.md`,
  `book/src/cookbook/testing.md`, строку «Current forms» в `AGENTS.md` той формы, которую он меняет,
  записи `docs/gaps.md`, факт которых он меняет (каждая задача ниже называет свои), и добавляет
  фрагмент `changelog.d/`. Принятый ADR, который предписывает убираемую форму (например,
  ADR-0083, ADR-0264, ADR-0272 про `HeadlessHost`), получает в том же PR пару `Supersedes` /
  `Superseded-by` на ту часть, которую PR меняет; его тело не переписывается.
- Старые формы, которые уходят: `lay_out` и все `lay_out_*`, `LaidOut`, `Harness`,
  `harness::mount*`, `dispatch_pointer_*`, `PointerScript` и его четыре построителя,
  `find_by_render_type` и его `try_`/`find_all_` формы, `A11yQuery`, `ProbeRoot`,
  `ScriptedSink`, `HeadlessSink`, `pump_report`; `HeadlessHost` как публичный
  тип с TP17; `Window`, `ElementLocator`, `Element`, `Expect`, `SoftExpect` драйвера с TP18.
  Форма получает `#[deprecated(note = "use …")]` в том PR, где на `main` есть её замена; до
  этого её строка в `docs/gaps.md` называет, чего замене не хватает. Ещё не перенесённый модуль
  тестов несёт на строке `mod`, а где модуля нет (бенч, модульный тест в `src/`) на самом
  элементе, `#[expect(deprecated, reason = "ADR-0400: moves to Tester with its lay_out
  harness")]` или причину, которая называет свою форму.
- Прогресс считает использования, а не маркеры (маркер на модуле не видит новый вызов внутри):
  `rg -c '\b(lay_out\w*|LaidOut|harness::mount\w*|dispatch_pointer_\w+|PointerScript|(try_)?find(_all)?_by_render_type|A11yQuery|pump_report)\b' --glob '*.rs' crates packages src tests`,
  число только падает.
- Изменение схемы протокола называется в теле PR построчно; версия протокола берётся следующая
  свободная на момент PR.
- Опыт, названный в задаче, ставится до её размножения; его число записывается в `design.md`
  вместо предсказания, а если оно меняет решение, то и в ADR-0400.
- Перенос файлов тестов идёт по одному крейту: сначала один файл, результат читается, бриф
  исправляется, затем остальные.
- TP5, TP18, TP20 и TP21 трогают `flui-rendering`, `flui-painting` и `flui-engine`, которые
  `AGENTS.md` открывает только задачам render-scaling и исправлениям дефектов: эти задачи меняют
  лишь фичу `testing` или новые фичи тестовой поддержки и тесты крейта, и каждая ждёт решения
  координатора о том, что это не изменение конвейера, прежде чем начаться. TP2 получила такое
  решение на `flui_rendering::audit` (обход готового кадра, только чтение) и три геттера
  `flui-painting` (`ShapedParagraph::span_weights`, `ShapedRun::font_size`, `ShapedRun::color`):
  раскладка, отрисовка, слои и фазы не меняются.

## Основание

### TP1. Протокол: соединение и рост словаря

- **Что:** `flui_protocol::client::Connection` (с `finish`) и
  `CallError::Unanswered { may_have_run, released }`; корневая форма `Locator`;
  `Expectation::{Visible, Description}`; у `UnsettledCause` поля `window`, `owner`, `site`,
  `cleared_by` и тип `ClearedBy`; `SettleScope` в `WaitOutcome`; новые `UnsettledReason` (причины
  хоста, тикер); `WaitEnd::Idle` в поле `end` у `WaitOutcome`; `approx_eq` у `LogicalRect`;
  платформенная конвенция и безопасная область в `Placement`; виртуальный указатель в
  `InputSource`; `input::plan` и путь ОС, который его проигрывает (понижение в инъекцию строит
  TP2, в строки `HostInput` — TP4); метод `element.scroll_until_visible`;
  таймаут действия в запросе жеста, который разговор считает удержанием окна (ADR-0288 §4);
  жесты синтетического и семантического путей в таблице методов отвечает агент, путь `os`
  собирает драйвер; `AuditRule::TextContrast`; типы отчёта переезжают из `flui-driver`.
- **Проверка:** nextest `flui-protocol` с таблицей написаний, схемой и таблицей методов;
  `rg 'flui_driver::report' --glob '*.rs'` = 0.
- **Состояние:** сделано, в `main`. `Connection` реализует
  `flui_driver::Driver` над одним окном, у которого было содержимое при первом вызове: к нему
  идут каждый вызов, ожидание, ввод и конец; вызов без окна адресуется ему
  (`Addressed::address`), вызов с другим окном отказан `invalid_argument` до отправки; закрытое
  окно не заменяется, каждая операция получает `gone`, а отпускание в конце считает закрытое
  окно ничего не держащим. `Unanswered` даёт только таймаут агента (`Awaited::Agent`, ответ
  агента `timeout` или собственный срок транспорта); зависший инструмент хоста — `Failed` со
  своим сообщением. Чтение не двигает кадр; действие и ожидание могут прогонять кадры и двигать
  часы (так и в ADR-0400 §1). Ответ на инъекцию ограничен `ActionSequence::plays_within`: размах
  и кадр (`STEP`) на тик; медленнее 60 Гц окно тратит запас таймаута ответа, и
  `Launch::frame_period` даёт headless такое окно. Приветствие агента перечисляет устройства,
  которые доставляет его инъекция (`capabilities.pointers`, виртуальный указатель среди них), и
  `Driver::capabilities` берёт их оттуда. Путь ОС отказывает в том, что не шлёт ни одна полоса, и
  в том, что отказывает план (`steps::admit`), до блокировки рабочего стола. Приватный трейт
  транспорта драйвера переименован в `Transport` и остался под ним: протокольный `Connection`
  обобщён по методу и не может быть объектом, а транспорту нужны hello, события и методы не окна.
  Ожидание кончается полем `end: WaitEnd` (`satisfied`, `unsatisfied`, `idle`) вместо
  `satisfied: bool`. `site` причины несёт `overlay::SourceLocation`, а не новый тип. Имена:
  `report::UnpassedCheck` (не прошедшая проверка: провал или нельзя проверить; построители,
  которые понадобятся `Tester`, добавит TP3), `client::ClockReading` (номер кадра пока не
  заполняет никто), `input::TimedInput`. `plan` ограничивает проигранный план (шаг на каждое
  движение без длительности), а не только длительности последовательности; путь ОС отказывает в
  прокрутке строками (`os_line_scroll`); повтор трассы другого протокола отказан
  `Error::Version`. Понижение плана в строки `HostInput` — TP4. Протокол 0.32, схема
  `tests/schema/protocol-0.32.json`; в `BREAKING` записаны обязательные `UnsettledCause.cleared_by`
  и `WaitOutcome.end` и удалённое `WaitOutcome.satisfied`.
- **Доказательства:** `cargo test` (heli и nextest на машине нет): `flui-protocol --all-features`
  18 + 59 + 2, без фич 9 + 27 + 2; `flui-driver` с фичами и без 399 + 1 + 1;
  `flui-semantics --all-features` 68 + 81 + 7; `flui-runtime` 151 + 1 + 97 + 6 + 2; `flui-cli`
  183 + 66 (до последнего раунда: код CLI не менялся, `cargo check -p flui-cli --all-targets`
  чист); `flui-testing` 15 + 188 + 11 (3 ignored, ни одного нового); `flui-app --lib
  agent::served` 11. clippy `--all-targets -D warnings` чист у `flui-protocol` и `flui-driver` (с
  фичами и без) и `flui-runtime`. `cargo check -p flui-driver --all-targets` чист для
  `aarch64-apple-darwin` и `x86_64-pc-windows-msvc` с подставным компилятором C (пустые объекты:
  SDK целей на машине нет, код C не проверен). Новые тесты падают без строк, которые держат:
  проверено, сломав каждую строку (окно соединения, адресация вызова без окна, отказ другому
  окну, закрытое окно в конце, срок транспорта как `Agent`, `Host` у adb, xcrun, их подставных,
  Chrome, обхода UIA и снимков пикселей, кадр на тик в границе ответа, длительность объявления,
  граница таймаута у составленного жеста, устройства из приветствия, отказ до блокировки, граница
  проигранного плана, `via`/`os` агента, фильтр возможностей, удержание жеста, `cleared_by`
  каждой причины). Сайты `Host` у AT-SPI, AX и снимка ScreenCaptureKit и у BiDi не достижимы на
  Linux и тестом не закреплены. `rg 'flui_driver::report' --glob '*.rs'` = 0. Ни один случай
  trybuild не называет изменённые типы.

### TP2. Рантайм: один список причин, ответы на методы, жесты в агенте

- **Что:** `Unsettled` с `wake()`; `UiRuntime::unsettled` (половина рантайма: `cleared_by`
  выводится из его состояния, кадр, который должна поверхность, не входит) и
  `answer_settled(now, HostHalf)`; `unsettled_causes` удалён. `HeadlessHost` собирает `Unsettled`
  после своих шагов хода (`ask_owed_frames`, наблюдения), будится по `Unsettled::wake`, и по нему
  работают `pump_until_settled`, `time_to_next_frame` и ответы на `wait.settled`; ожидание на
  виртуальных часах ограничено и временем, и 10 000 ходов без сдвига часов; `Idle` только при
  `HostHalf::Complete` и причинах `Test`. Рантайм отвечает на `wait.settled`, `wait.frames`,
  `audit.accessibility`, `perf.start`, `perf.stop`. `TargetSize` по области попадания внутри окна и клипов, которые не прокручиваются, живёт в
  `flui-semantics`, `TextContrast` в `flui-rendering::audit` (тот же код, что FD23 спеки
  `flui-driver`); `audit.accessibility` зовёт оба. Агент сам отвечает на жесты: держит действие до
  actionable на двух кадрах в пределах его таймаута, срок удержания будит хост, по истечении
  действие снимается; вводит по границам кадра, где проверка прошла; так же `scroll_until_visible`.
  `agent_input` зовёт `input::plan`. Из FD20 задача берёт ответы рантайма на `perf.start` и
  `perf.stop` с `PerfReport`, из FD21 правило размера цели и ответ `audit.accessibility`; остальное (бюджеты
  и `perf.expect`, порядок фокуса, `audit.alternatives`, сценарий `a11y-audit`) остаётся в FD20 и
  FD21.
- **Опыт:** E4, E8.
- **Проверка:** строки подтверждения ADR-0400 для `flui-runtime`: таблица по строке на
  `UnsettledReason` (согласие settle хоста и `wait(Settled)`, имя причины и её `cleared_by`, общее
  устоявшееся состояние); удержанная работа не будит цикл и делает ложное ожидание `Idle` с её
  именем; `Absent` и причина `Outside` не дают `Idle`; срок в доли миллисекунды достигается;
  таймер, взводящийся на тот же миг, заканчивает ожидание по пределу ходов с его именем;
  перерисовка при взведённом повторе будит в момент повтора; тикер в скрытом `IndexedStack`
  назван; по тесту на каждый метод, убранный из `not_answered!`; действие, ждавшее устойчивости,
  вводит по границам кадра, на котором прошло, а просроченное не вводит никогда.
- **Состояние:** сделано, в `main`.
  - Список причин. `flui_runtime::settledness::Unsettled` пополняется методом того, что снимает
    причину (`next_frame`, `deadline`, `test`, `outside`), и метод сам пишет `cleared_by` и
    `due_in_ms`; то, что только будит цикл, — `wake_at` (срок) и `wake_at_once` (кадр сразу).
    Сроки рантайма перечислены один раз (`UiRuntime::visit_armed_deadlines`), их читают и
    `next_wake`, и `UiRuntime::unsettled`; запас кадров в полёте входит в оба только там, где хост
    его должен (`RuntimeHostServices::with_floor_owed`). Рантайм узнаёт при постройке, собирает ли
    хост свою половину (`RuntimeHostServices::composes_host_half`): `HeadlessHost` собирает список
    и зовёт `answer_settled(Complete)` после `pump` только пока ожидание агента припарковано
    (`UiRuntime::awaits_settled_answer`); остальные хосты отвечают половиной рантайма через
    `AgentSide`, когда кончается внешний ход (`runtime_only`, никогда `idle`). Ожидание, читающее
    устойчивость, таймаут любого ожидания и конец `Idle` отвечаются только из `answer_settled`.
    Предел 10 000 ходов считает каждое ожидание в рантайме; цикл хоста
    `HeadlessHost::run_until_answered` останавливается на нём же; его вызывает `Headless` (TP3).
  - Чья причина. Перерисовка, запланированный кадр, работа дерева и движение указателя названы
    окном, работу которого обслужит следующий кадр; скрытое окно, окно с полной очередью кадров и
    окно с потерянным устройством не названы ни в одной причине. Повтор упавшего кадра держит
    только причины своего окна (`UiRuntime::list_for_next_turn`, одно правило и для половины
    хоста). То, что агент просит для себя (кадры удержанного действия, кадры ожидания, считающего
    кадры, долг чтения), — побудка, не причина: ложное ожидание кончается `idle`, пока действие
    удержано; ожидание кадров не кончается `idle` никогда. Ввод, который действие поставило в
    очередь, — работа приложения, пока не проигран. Причина несёт окно; `owner` и `site` пусты:
    `flui-animation` не даёт рантайму прочитать `ControllerOrigin` тикера.
  - Ход часов в цикле ожидания: причина следующего хода обслуживается сразу, а взведённая этим
    же ходом снова — через период кадра или в ближайший срок, если он раньше; так записано в
    ADR-0400 §3. Иначе работающая анимация не двигала бы часы.
  - Аудит. `audit.accessibility` отвечает правилами `unnamed`, `target_size` и `text_contrast`;
    `focus_order`, `no_alternative` и `alternative_differs` идут в `not_checked` и остаются в FD21.
    Размер цели судится по минимуму основного указателя окна (находка его называет), по области
    попадания внутри окна и клипов, которые не прокручиваются, с допуском 0,005 логического
    пикселя (`MinimumTarget::admits`, общий с проверкой альтернатив жестов); встроенная в текст
    ссылка и цель внутри большего кликабельного предка не судятся. Контраст сравнивается точно, без
    допуска; текст, фон которого сцена не определяет, и текст выключенного элемента идут в
    `not_checked`, прозрачный текст не судится. Ответ несёт не больше `AuditReport::MAX_FINDINGS`
    находок и считает остальные в `truncated` (протокол 0.33, только добавление поля).
  - Perf. Замер принадлежит аренде, через которую его начали (до восьми на окно); время кадра —
    его работа от построения до конца отрисовки, без ожидания vsync; пропущенный кадр — работа
    дольше периода, janky — пропущенный дольше `jank_multiplier` периодов и входит в оба счёта.
    `input_to_present` считается от маршрутизации ввода до показа его кадра, о котором сообщила
    платформа (ADR-0347); на хосте, окна которого о показе не сообщают, он `None`.
  - Жесты. Сборка каждого жеста одна, `flui_protocol::input::gestures`; ею пользуются агент и
    драйвер. Путь жеста решает одно правило драйвера (`choose_path`), и агент получает решение как
    `via`. `HeldActs` держит до 64 действий окна; действие пробуется при приёме, на каждой границе
    кадра и на ходу без кадра после срока, и каждый выход отвечает один раз (выполнено, отказано,
    срок, окно закрыто, аренда отпущена, паника). Ввод, поставленный действием, несёт его срок: не
    начатый к сроку снимается, и действие отвечает `timeout`. `agent_input` играет план
    `input::plan`; срок ответа считает и время проигрывания (`Addressed::holds_for`). Строгий
    локатор решает одно правило (`flui_protocol::locator::resolve_strict`) у агента и у драйвера.
  - Умолчания жеста. `gestures::Defaults` несёт то, что решают настройки окна: длительность
    долгого нажатия, скорость и наименьшую длину штриха, наименьшую длину перетаскивания и
    указатель тапа, двойного тапа и перетаскивания (основной указатель окна). Агент берёт их из
    `GestureSettings` окна (`window_defaults`), драйвер — `Defaults::WINDOWLESS`. Окно, которому
    для долгого нажатия нужно дольше `Defaults::LONGEST_LONG_PRESS_MS`, отказывает и называет
    длительность; бросок, чей штрих короче отсчётов трекера скорости, и щипок внутри slop окна
    отказаны; перетаскивание держит касание неподвижно `SWIPE_SETTLE_MS` перед отпусканием и
    отказано внутри slop. Размах жеста агент берёт из показанной части элемента
    (`flui_semantics::ActionabilityReading::shown`), драйвер из границ, которые несёт провод.
  - Не закреплено тестом: действие, чья проверка прошла, пока играет ввод другой аренды, уходит
    позже своего кадра (запись в `docs/gaps.md`).
  - Остаётся: сборки рантайма на ручных часах, которые тесты контрактов пишут сами (`agent_rig`,
    стенды `settledness.rs`, хук, собирающий окна), переезжают в `flui_runtime::testing` вместе с
    будящим хуком, который умеет паниковать (ADR-0243); туда же копии хука, хранящего окна
    (`Windows`), и стоков `Shown` и `Discard`: стоку хватает `ScriptedSink` (чтение 4, № 19).
  - Остаётся: миг, когда истекает чтение, которое должно действие (срок, время проигрыша и
    `STEP`), не закреплён тестом ни на одном из трёх мест (ввод, семантическое действие, найденный
    `scroll_until_visible`): тест на скрытое окно проверяет только верхнюю границу (чтение 4, № 9).
  - Остаётся: сумма времени проигрыша в `Script::then` не закреплена: ни один тест не обрезает
    сценарий из фокусирующего тапа и клавиш или текста (чтение 4, № 10).
  - Остаётся: аренда держит `Contact` на каждое имя источника указателя всю жизнь и ищет его
    линейно; это было до TP2, но число контактов не ограничено (чтение 4, № 16).
  - Остаётся: `gestures::GestureError` повторяет путь модуля; его берёт проход переименований
    (чтение 4, № 18).
- **Доказательства:** четыре чтения перед слиянием (по семь линз и судья); подтверждённое
  четвёртым чтением исправлено или записано выше. Последние прогоны `cargo heli nextest run
  --locked` на голове, что сливается: `flui-protocol` 46, `flui-semantics` 156, `flui-runtime`,
  `flui-driver` и `flui-rendering` вместе 1004 (1 пропущен), все прошли; clippy `--all-targets
  -D warnings` чист у этих пяти крейтов. Мутационный прогон cargo-gamma на более ранней голове:
  2102 мутанта, 90,2 % убито; на исправлениях четвёртого чтения не запускался. Тест каждого
  исправления четвёртого чтения падал с откатанной строкой (откат в рабочем дереве, прогон,
  возврат). `flui-testing` и `flui-app` на этой голове не прогонялись.

### TP3. `Tester` на `Connection`

- **Что:** `Headless<Observed>`; чтения как ходы без кадра; глагол заканчивается ходом, который
  разбирает поставленное его кадрами; цикл ожидания уходит из `Tester`; `Find<Q>`;
  матчеры-данные; `Tester::with(GestureOptions)`; `checks`; `Diagnosis`; отчёт держит первый
  отказ, мягкие отказы, «мог выполниться» и живые `TestError`, `Drop` по правилам ADR-0400 §7 в
  режиме «только отчёт»; `held_keys` удалён, ввод держит аренда агента; `connection_mut`; канал
  вместо `Arc<Mutex>`; `V: Clone` снят. Переходят 16 файлов с `Tester::mount`, восемь файлов
  `book/src/tutorial`, `book/src/mapping.md` и три шаблона `flui-cli`, которые пишут тест в новый
  проект, с тестом шаблонов.
- **Опыт:** E6 до начала.
- **Проверка:** nextest этих крейтов, `-p flui` и `-p flui-cli`;
  `rg '\.to_(exist|be_|have_)' --glob '!crates/flui-driver/**' crates packages src tests book` = 0
  (`Expect` драйвера живёт до TP18); чтение не меняет номер кадра; строки подтверждения
  ADR-0400 про `Drop` (паника, ошибка через `?`, ожидаемая ошибка до утёкшего тикера, клавиша,
  нажатая в конце теста); аккорд после `Gesture`, оставившего клавишу нажатой, не шлёт второго
  нажатия; compile-fail на `tap(&Find<Many>)`.
- **Состояние:** ядро на `main` (#3189), шаблоны `flui-cli` перешли там же. Построено:
  `flui_testing::scenario` (`Tester<C: Connection>`, `Headless<Observed>` с `VirtualClock`,
  `Find<One>`/`Find<Many>`, `matcher`, `TestError` и `Diagnosis`, отчёт и `TestReport`),
  `flui::testing::scenario` в фасаде; `held_keys` удалён из старого `Tester`, его `press_keys`
  идёт актом `element.press_keys`, а агент не нажимает и не отпускает клавишу, которую аренда
  держала к началу акта. Старые `tester::{Tester, Expectation, TestError}` и функции `find`,
  возвращающие `Locator`, помечены `#[deprecated]` (их пользователи перечислены в пункте
  ADR-0400 в `docs/gaps.md`). Этим изменением перешли: `tests/facade_smoke.rs`,
  `crates/flui-system/tests/dialogs.rs`,
  `crates/flui-testing/tests/self_rescheduling_local_post_frame.rs` (простой кадров проверяется
  через `connection_mut().advance(FRAME)`), все файлы `book/src/tutorial`,
  `book/src/cookbook/testing.md` и `book/src/mapping.md`, а `tests/agent_workflow.rs` — всё,
  кроме чтений дерева рендера (их перенёс первый срез TP4). Раунды плато `perf.rs` у
  `flui-widgets` (`round_of_presses`) и `flui-material` (четыре раунда почтового приложения)
  перешли на `scenario::Tester`: раунд, который кончается устоявшимся, кончается `finish` с
  проверками конца (у флажка и переключателя почтового приложения появились подписи: аудит конца
  отказывает элементу без имени), а три раунда с работой в полёте кончаются `finish_unchecked`
  с причиной, так что тестер снимает корень с этой работой и затем закрывает окно; прежний
  `Tester` ронял хост, не снимая корня. Остаётся на старом `Tester`: тест
  `presentation_lifecycle_subscription_runs_through_the_facade` фикстуры
  `tests/fixtures/facade_extensions.rs` и фикстура `tests/fixtures/acceptance_app/testing.rs` (им
  нужны закрытие окна, перезапуск приложения, чтение дерева виджетов и ввод через метод ввода,
  которых у `scenario` нет) и собственный набор старого `Tester`
  `crates/flui-testing/tests/tester.rs` (уходит вместе с ним).
  `rg '\.to_(exist|be_|have_)' --glob '!crates/flui-driver/**' crates packages src tests book`
  даёт 41 строку вместо 95: из них 26 — старый `Tester` (`src/tester.rs`,
  `tests/tester.rs`), остальное — другие методы с тем же префиксом (`to_be_bytes` и
  подобные), которые поиск не отделяет; ноль наступит, когда уйдёт старый `Tester`.
- **Доказательства:** модуль `tester_scenario` в `tests/main.rs` `flui-testing`:
  `a_read_leaves_the_frame_number_unchanged`, `a_caught_panic_then_drop_skips_the_end_checks`,
  `an_error_through_the_question_mark_then_drop_skips_the_end_checks`,
  `an_expected_error_dropped_before_a_leaked_ticker_reports_the_ticker`,
  `a_test_that_ends_holding_a_key_passes_its_end_checks`,
  `a_chord_after_a_gesture_that_left_a_key_down_sends_no_second_press` (жест здесь — `Gesture`,
  посланный `Tester::perform`); trybuild `scenario_ui` (`tap_on_many`). Каждый
  падает с откатом своей строки; тест про клавишу в конце слушает окно глобальным обработчиком
  клавиш, который переживает снятие корня, и падает, если конец не отпускает аренду или не
  проигрывает поставленное ею отпускание.

### TP4. `Frame`, жесты, `Unobserved`, `measure`; пилот на `flui-cupertino`

- **Что:** `Frame` и типизированные чтения, `Gesture`, `fixture::Constrain`, `WindowSpec`,
  `VirtualClock` с `pump`, `pump_for`, `settle` и `freeze_at`, `Headless<Unobserved>` с
  `perform`; `Tester::measure` над `flui_testing::perf::measure` (ADR-0396 §1, уже на `main`, с
  окном сбора `flui_perf_collected_window`);
  `input::plan` понижается в строки `HostInput`, которые воспроизводит таблица соответствия
  (ADR-0400 §2), одной функцией для них, инъекции и пути ОС;
  `scenarios!` с `each`; `Tester::replace_root` и `Tester::platform` у `Headless`; старые формы с построенной заменой
  помечены устаревшими, пункт ADR-0400 в `docs/gaps.md` называет их; тесты `flui-cupertino`
  (11 файлов и его цель `perf`) переходят там, где у тестера есть нужное чтение, остальные
  называют чтение, которого ждут.
- **Опыт:** E1, E2, E3, E7.
- **Проверка:** nextest `flui-cupertino`; счётчик использований из правил по
  `packages/flui-cupertino` только убывает и равен числу мест, ждущих названного чтения (0, когда
  все чтения построены), и `rg -w HeadlessHost --glob '*.rs' packages/flui-cupertino` = 0;
  `FLUI_PERF_BASELINE=check` по правилу E2; `measure_unobserved_matches_pump_report`;
  `freeze_at` на `ActivityIndicator` даёт снимок, повторяющийся байт в байт; compile-fail на
  `Frame` при обобщённом `C: Connection` и на `settle` у не-`VirtualClock`.
- **Состояние:** сделаны первый срез и пилот на `flui-cupertino`; счётчик по крейту из
  проверки — 0, его цель `perf` тоже: `control_cost`, через который она мерит, считает элементы
  и объекты рендера на тестере. Построено: модуль
  `flui_testing::frame` (`Tester::frame` у
  `Tester<Headless<_>>`, `Frame` с чтениями всего кадра `only`, `render_all`, `layers`,
  `element_count`, `render_object_count`,
  `draw_list`, `report` и чтениями у элемента `geometry`, `read`, `draw_commands` у `Observed`;
  `RenderGeometry`, `DrawList`, `LayerOutline`), `flui::testing::frame` в фасаде;
  `scenario::gesture` (`Gesture`, `Pointer`, `Keys`, `GestureError`) и
  `Tester::perform`/`try_perform` у обеих глубин `Headless`: у `Observed` через аренду агента, у
  `Unobserved` строками `HostInput`, в которые план понижает
  `flui_runtime::input_lowering::host_input`, той же функцией понижения, что у инъекции агента
  (последовательность, которая кончается с
  нажатым, отказана: аренды нет); `Headless<Unobserved>` (`Tester::mount_unobserved`) с `pump`,
  `pump_for`, `frame`, `settle`, `freeze_at` и концом без аудита;
  `Tester::measure`; запечатанная граница `scenario::Target`; `TestError::NoRenderObject` и
  `RenderObjectCount`; один счёт кадра `HeadlessHost::pump_reported` у `pump_report` и тестера;
  `scenario::WindowSpec` (размер, масштаб, платформа, безопасная зона; `default`, `phone` по
  iPhone 15, `desktop` по MacBook Air M1; `try_safe_area`), который держит `TestWindow`
  (`TestWindow::new(spec)`, `TestWindow::platform` удалён), одна сборка окна хоста из
  `TestWindow` у обоих тестеров и `HeadlessWindow::with_scale_factor`, открывающий окно в его
  масштабе; `fixture::Constrain` (`tight`, `loose`, `new`) и `flui::testing::fixture` в фасаде;
  `scenarios!` (`flui::testing::scenarios!`, `macro_rules!` с путями `$crate`): `root:` — путь к
  функции, которая строит корень, `window:` — выражение `WindowSpec`, список сценариев с
  атрибутами; на каждый — `#[test]` `headless::<сценарий>` над `Tester::mount_in` и
  `pub fn each<C: Connection>`; `scenario::Connection` переэкспортирует соединение протокола.
  `Tester::replace_root` у `Tester<Headless<_>>` (как `WidgetTester.pumpWidget` Flutter
  3.50.1): `Headless` монтирует вид теста под закрытым корнем-слотом без объекта рендера и узла
  семантики, замена пишет слот, ставит перестройку этого корня и показывает следующий кадр (сразу
  или когда наступит повтор пропущенного), который сохраняет `Frame::report`; вид того же типа и
  ключа обновляется на месте с состоянием, другой заменяет дерево; конец отпускает вид слота до
  чтения `DropLedger`.
  `Tester::platform` у `Tester<Headless<_>>` (модуль `scenario::platform`; как
  `tester.platformDispatcher` с его `*TestValue` и `tester.view` Flutter 3.50.1) даёт
  `TestPlatform` с `set_system_preferences`, `set_motion` (`MotionOverride` приложения),
  `set_window_focused` и `set_window_visible`: каждая запись — шаг журнала, идёт через собственный
  вход `HeadlessHost` для этого сообщения и не запускает кадр; среда выполнения слышит её сразу
  (слушатель жизненного цикла срабатывает внутри записи), а то, что она меняет в дереве, строит
  следующий `pump`. Запись после конца падает, как любой шаг. Закрытия окна среди них нет: оно
  выводит из работы среду выполнения тестера.
  `Node` протокола 0.37 (`Tester::read`, `Tester::snapshot`) несёт `level`, уровень заголовка
  с единицы, у узла роли `heading`, и `selected` у любого узла, семантика которого несёт
  состояние выбора, какой бы ни была его роль (как `SemanticsFlag.isSelected` Flutter 3.50.1);
  `ActionName::ShowContextMenu` (`show_context_menu`) агент в процессе перечисляет у узла с
  действием AccessKit `ShowContextMenu` (его даёт долгое нажатие) и выполняет через
  `element.perform_action`. `Tester::secondary_tap` нажимает вторичной кнопкой (как `tap` с
  `kSecondaryButton` у Flutter 3.50.1): правый щелчок указателем, у которого нет семантической
  формы. `show_context_menu` — отдельный запрос вспомогательной технологии, и виджет сам решает,
  к чему его привязать (`GestureDetector` — к долгому нажатию), поэтому политика, требующая
  семантического пути, отказывает такому шагу с `not_supported`. Нормализованная проекция оставляет выбор только у ролей, которые UI
  Automation даёт как `SelectionItem`, и не пишет уровень, так что проекции процесса и ОС одного
  состояния совпадают. Линия UI Automation читает `HeadingLevel` или `Level` заголовка, линия
  AT-SPI — его атрибут `level`; линии macOS, симулятора iOS и Android уровня не читают, и
  модуль каждой говорит почему.
  Помечены `#[deprecated]` формы, у которых замена на `main`: `LaidOut::find_by_render_type`,
  `try_find_by_render_type` и `find_all_by_render_type` (`Tester::frame` с `Frame::only`,
  `render_all`, `geometry`) и `LaidOut::pump_report` (`Frame::report` после `Tester::pump`,
  `Tester::measure`); внутри крейта их тела идут через закрытый `render_ids_named`. Их
  пользователи несут `#[expect(deprecated, reason = "ADR-0400: …")]` на строке `mod` или на
  элементе: 25 модулей `widgets_it` и цель `perf` `flui-widgets`, три теста `material_it` (`scaffold`, `ink_well`, `text_field`) и помощник модуля `drawer`
  `flui-material`, `lifecycle_panic_containment`,
  `runtime_driver` и `harness_report` в `scenario_frame` `flui-testing`, `not_shown_retry`
  `flui-runtime`. Остальные формы списка не помечены, потому что их замены нет: `lay_out` и
  `LaidOut` (у тестера нет числа элементов, зависимых от унаследованного,
  reassemble, масштаба, менеджера фокуса), `Harness` и
  `harness::mount*` (нет
  чтения дерева виджетов), `dispatch_pointer_*` и `PointerScript` (их пользователи ведут
  `LaidOut`, `Harness` или сам хост), `A11yQuery` (нет чтения опубликованного дерева AccessKit),
  `SignalProbe` и `ProbeRoot` (у `Recorder<V>` нет формы отпущенного сигнала
  `ProbeSignals::released`), `ScriptedSink` и `HeadlessSink` (нет
  `TestSink`), публичный `HeadlessHost` (TP17), типы драйвера (TP18); список с причинами — в
  `docs/gaps.md`.
  Перешли: модуль `render_tree` в `tests/agent_workflow.rs`, `tests/fixtures/facade_extensions.rs`
  (рисование, долгое нажатие с удержанием, перетаскивание), кроме теста
  `presentation_lifecycle_subscription_runs_through_the_facade` (закрытие окна).
  `tests/fixtures/acceptance_app/testing.rs` не перешёл: ему нужны перезапуск, управление окном,
  `inspect_widget_tree` и ввод через метод ввода. `settle` и `freeze_at` у `Unobserved` ждут по
  собственному списку причин хоста, как и его конец.
  Пилот на `flui-cupertino`: все 60 тестов крейта, которые монтировали харнесс виджетов,
  перешли. Последний, `each_item_is_one_node_its_click_reaches_on_tap`, ждал не чтения, а
  исправления: элемент `CupertinoTabBar` не нёс роли, а AccessKit не даёт действия узлу с
  состоянием выбора вне роли элемента выбора, так что щёлкнуть элемент не могли ни программа
  чтения с экрана, ни `element.perform_action`. Теперь ряд элементов – список вкладок, элемент – вкладка
  (как назначение `NavigationBar` material во Flutter 3.50.1), и `select` (щелчок AccessKit)
  доходит до `on_tap`. Восемь тестов, которые держали собственный реестр кадров (`Vsync` в
  `VsyncScope`), читают то же через окно: бегущий контроллер — причина `Ticker` в
  `freeze_at(Duration::ZERO)`, «реестр пуст после размонтирования» — ни одной такой причины после
  него (в `unmount_releases_the_controller` и переносе затухания кнопки — при двух смонтированных
  и включённых `TickerMode`, чьи реестры держали бы окно оставленным контроллером); перенос в
  другой реестр — перенос под
  `GlobalKey` (`KeyedSubtree` в `tests/common`) из одного `TickerMode` в другой, где покинутый
  выключен, так что контроллер, оставшийся в нём, встал бы; ручной тик реестра теста отпал, а
  фаза после переноса сверяется с формулой Flutter, где ноль цикла сдвинут на время между
  последней выборкой и первым тиком нового реестра (`DrivenController::rebind` сохраняет
  последнее выбранное время). Безрегистровое место индикатора — поддерево под
  `VsyncScope::detached`, которое даёт приложение, а не корень. Эффект краски узла — значение
  `RenderAnimatedOpacity::opacity` через `Frame::read` и число слоёв `Opacity` в
  `Frame::layers`; удержанный контакт — последовательность, собранная руками и отданная
  `perform`: аренда ввода агента держит касание между шагами, и следующая последовательность
  того же указателя его поднимает, уводит или отменяет; бесконтактная активация — `invoke`
  через `element.perform_action`. Чтения, держит ли реестр незапущенный контроллер, у тестера нет:
  приложение его не видит, и тест активации проверяет, что ни одна причина `Ticker` не
  появилась.
  Два теста акцента `theme.rs` (`an_unset_primary_follows_the_system_accent` и
  `a_forced_brightness_or_a_light_accent_keeps_the_theme_legible`) пишут предпочтения через
  `Tester::platform` на `Unobserved`. Четыре из перешедших читают у `Node` то, что дал протокол 0.37:
  `the_middle_announces_as_a_level_one_heading` — уровень заголовка, три теста
  `assert_button_announcement` `CupertinoButton` — действие `show_context_menu`, а то, что метка
  слита в один узел, — в `Tester::snapshot`. Ещё восемь —
  тесты замены корня (`pump_widget`): шесть без своего реестра кадров, живая смена уровня в
  `an_elevated_level_picks_the_elevated_variants` и
  `animating_starts_and_stops_a_mounted_indicator`, у которого бегущий контроллер реестра читает
  причина `Ticker` в `freeze_at(Duration::ZERO)`; они заменяют корень через
  `Tester::replace_root`, а `MediaQuery` или `CupertinoUserInterfaceLevel`, которые тест пишет
  сам, стоят внутри заменяемого корня. Перешедшие тесты читают кадр через `Frame::only`,
  `render_all`, `draw_list`, `layers` и `Frame::read` у
  `find::root()`, вводят через `tap`, `press_keys` и `Gesture` с `perform` (в точке окна там,
  где тест закрепляет само место: край окна у свайпа назад, точка страницы под сокращённым
  движением, конец точек `CupertinoPageControl`), окно задают `WindowSpec`, нестрогие
  ограничения — `fixture::Constrain`; `settle` заменил счёт кадров до конца перехода,
  `freeze_at(Duration::ZERO)` без причин — проверку «кадров не просит». Кнопки этих тестов
  получили подпись: аудит конца отказывает кнопке без имени. Индикатор, который крутится, пока
  смонтирован, кончается `finish_unchecked` с причиной. Цель `perf` мерит через
  `flui_testing::control_cost`, который монтирует колонку строк дважды: на
  `Tester::mount_unobserved`, где ключи `elements` и `render_nodes` — разность
  `Frame::element_count` и `Frame::render_object_count` двух колонок на строку (тестер затем
  кончается `finish` с проверками), и на голом `HeadlessHost`, где он мерит кучу монтирования и
  первого кадра. `Tester::measure` для монтирования не подходит: тестер появляется, когда
  монтирование кончилось, а `Cost` не несёт живых байт. Кучу на тестере не мерит: собственное
  состояние тестера (журнал шагов, два отчёта кадра, книга дропов, хранилище окна, корень-
  слот) — 14 аллокаций и 2 560 живых байт на монтирование; разности контролов от этого не
  меняются, а `text_bytes` у `raw_button_over_text` (живые байты всей колонки голых `Text`,
  делённые на строки) растёт с 8 588 до 8 591, и такой сдвиг базового файла решает владелец.
  Ни один ключ не сдвинулся, базовые файлы не тронуты. Крейт получил dev-зависимости `flui-objects`
  (типы объектов рендера для чтений кадра) и `flui-protocol` (`Role`, `LogicalPoint`,
  `ActionSequence`, которые `scenario` не переэкспортирует).
  Строки `HostInput`, проигранные на headless-хосте без агента, сравниваются в
  `gesture_conformance` с инъекцией агента и путём ОС: девять видов жеста, расхождений 0 (E8).
  `settle`, `try_settle` и `freeze_at` у `Tester<C>` с обобщённым `C: Connection` не компилируются
  (нужен `VirtualClock`). Пример шаблона `counter` перечисляет свои сценарии `scenarios!`:
  `counter_increments` и `counter_content_is_centred` — функции над любым соединением в окне 480
  на 320, их тесты `tests::headless::<сценарий>`, и `cli_create` проверяет эти имена;
  `each_app_owns_its_state` монтирует два тестера и остался `#[test]`.
  Вне среза: проверка окна устройства
  (`Tester::attach` читает `Placement` и отказывает `TestError::WindowMismatch`; ждёт `Device`),
  цель `device`, которая гоняет `each` над `Device`, пометка остальных старых форм из списка
  правил. Опыты E2, E3 и E7 сняты (числа и решения — в строках таблицы опытов
  [design.md](design.md)). E2: ни одна perf-цель не перешла на `measure`. Окно `measure` не
  держит аллокаций тестера (журнал и отчёт кадра без кучи): у сценариев `flui-widgets` ни один
  ключ не растёт, у восьми равны все, у пяти на `pump_report` с кадрами со сборкой ключи кучи
  убывают на отчёт самого харнеса, а шести сценариям нужно то, чего у тестера нет. Цели `flui-material` и
  `flui-cupertino` несравнимы (`control_cost`). E3: ключи не нулевые, `Unobserved` остаётся.
  E7: нужен ключ 0 из 154 вызовов, локатор по ключу в протокол не входит (ADR-0400 §2).
  Не закреплено тестом: ход владельца в конце `perform` у `Unobserved` (последняя строка —
  кадр, который сам сливает очередь команд, а виджет не может поставить команду в неё через
  публичный API).
- **Доказательства среза:** модуль `scenario_frame` в `tests/main.rs` `flui-testing`:
  `a_typed_read_copies_the_geometry_of_the_render_object_under_the_element`,
  `a_typed_read_of_one_names_how_many_it_found`,
  `a_read_copies_a_field_of_the_render_object_under_the_element`,
  `draw_commands_read_the_elements_painting_and_leave_a_siblings_out`,
  `a_gesture_held_past_the_long_press_delay_is_a_long_press_and_one_held_short_is_not`,
  `a_gesture_refuses_an_unpaired_press_or_release`, `measure_unobserved_matches_pump_report`,
  `an_unobserved_settle_runs_an_animation_to_its_end`,
  `an_unobserved_repeating_animation_fails_a_settle_and_freezes_at_an_instant`,
  `an_unobserved_tester_performs_a_tap`, `a_gesture_taps_alike_with_and_without_an_agent`,
  `an_unobserved_gesture_left_holding_a_key_is_refused`,
  `an_unobserved_gesture_held_past_the_long_press_delay_is_a_long_press`;
  в `tester_scenario` —
  `an_unobserved_end_settles_reads_the_ledger_and_names_what_is_left_behind`; trybuild
  `scenario_ui` (`frame_on_a_connection`: `frame()` у `Tester<C>` с `C: Connection` не
  компилируется). Каждый тест падает с ручной поломкой своей строки (матрица в `to_window`,
  фильтр по типу, начало обхода с корня, выбор всех рисунков, `hold` без паузы, снятая проверка
  пар, отчёт кадра не сохранён, конец `Unobserved` без устаивания, `perform` у `Unobserved` без
  проигрыша, понижение без движений с нажатой кнопкой, без отказа в нажатом, отказ не тем
  объектом ошибки, что у агента, другой совет повтора, проигрыш строк без хода часов). Модуль
  `input_lowering` в `tests/main.rs` `flui-runtime`:
  `a_mouse_tap_lowers_into_its_inputs_with_a_frame_at_each_tick_end`,
  `a_two_frame_drag_moves_a_step_a_frame_between_its_press_and_release`,
  `a_sequence_that_ends_holding_input_is_refused`,
  `input_a_window_does_not_take_is_refused_as_not_supported`,
  `a_trackpad_gesture_lowers_into_a_pan_zoom_and_a_phased_scroll`,
  `a_trackpad_gesture_is_one_trackpad_pointer_of_the_agents_device`,
  `each_kind_of_input_lowers_into_the_rows_a_platform_delivers` (таблица); каждый падает с
  ручной поломкой (время от
  нуля, а не от начала; смещение в такте отброшено; проверка нажатого снята; `not_supported`
  отображён в `invalid_argument`; в таблице — видимое движение поднятого касания, повтор как
  первое нажатие, второй контакт как основной, насыщение вместо отказа за концом шкалы времени).
  Модуль `scenario_window` в `tests/main.rs` `flui-testing`:
  `a_view_reads_the_window_its_spec_names`, `the_agent_places_the_window_its_spec_names`,
  `a_spec_preset_opens_the_screen_it_names`,
  `a_child_under_constrain_is_laid_out_under_the_constraints_it_names`,
  `a_safe_area_that_no_platform_reports_is_refused`; в `window_scale_factor` —
  `a_window_opened_at_a_scale_presents_at_it_from_its_first_frame`. Каждый падает с ручной
  поломкой (окно без `with_scale_factor`, среда выполнения построена в масштабе 1, поверхность в
  логическом размере, окно без вставок, платформа не передана, `Align` вместо
  `UnconstrainedBox`, `loose` как `tight`, другой масштаб пресета, безопасная зона не
  записана). Модуль `scenario_macro` в `tests/main.rs` `flui-testing`: `headless::increments`,
  `headless::is_centred_in_the_window_it_names`, `headless::fails_under_its_own_name`
  (`should_panic`), `ending::headless::leaves_an_animation_running` (падает только в `finish`), `each_visits_the_scenarios_in_the_order_listed`,
  `a_scenarios_test_is_named_after_it`; в фасаде — модуль `facade_scenarios`
  (`each_lists_the_scenarios_in_order` и два теста `headless::…`), только через `flui::testing`.
  Падают с ручной поломкой (окно по умолчанию вместо `window:`, сценарий не вызван, одно имя у
  всех в `each`).
  Прогоны:
  `cargo test -p flui-testing --all-features --test flui_testing_it` (286 прошли),
  `cargo test -p flui-runtime --all-features` (178 модульных, 186 в `tests/main.rs`, 7 doc-тестов),
  `--test scenario_ui`, `-p flui --test facade_it -- agent_workflow` и
  `facade_consumer::external_consumers_extend_and_test_through_the_facade`,
  `-p flui-cupertino --test cupertino_it` (6 прошли), `-p flui --test facade_it -- acceptance`,
  `-p flui --features testing --test facade_it -- facade_scenarios` (3 прошли), doc-тест
  `scenarios!`,
  doc-тесты книги (`-p flui --doc book::`, 20 прошли), `-p flui-cli --test cli_it --
  generated_counter_project_compiles` (собирает и прогоняет тесты шаблона `counter`), clippy
  `flui-testing`, `flui-runtime`, `flui-cupertino`, `flui-cli` и `flui`
  с `-D warnings`.
- **Доказательства пилота:** `cargo test --locked -p flui-cupertino --all-features --tests`:
  `cupertino_it` 6 прошли (четыре таблицы по 8, 24, 16 и 12 случаев и два теста
  `page_control`), `perf` 3 прошли, в том числе с `FLUI_PERF_BASELINE=check`; clippy
  `--all-targets --all-features -D warnings` чист. Счётчик использований из правил по
  `packages/flui-cupertino`: 135 → 39; `rg -w HeadlessHost` = 0 и до, и после. Перешедшие тесты
  падают с ручной поломкой виджета: отрицание ответа о загораживании в `page_scaffold`
  (`content_runs_under_a_translucent_bar_and_below_an_opaque_one`), сигма размытия 9 вместо 10
  (`a_translucent_bar_blurs_its_backdrop_and_an_opaque_one_does_not`), `curves::LINEAR` вместо
  основной кривой въезда (`cupertino_app_slides_a_page_in_from_off_the_right_edge_over_500ms`),
  `back_gesture` ложь (оба теста свайпа назад), `on_tap` вкладок без `set_index`
  (`tapping_a_tab_item_switches_the_active_tab`,
  `out_of_range_controller_selection_reports_error_and_recovers`), снятое долгое нажатие кнопки
  (`a_held_press_long_presses_and_a_quick_one_taps`,
  `a_rebuild_that_adds_or_removes_the_long_press_reshapes_the_press`), значение без `%` и `floor`
  вместо `ceil` у `partially_revealed`. E1: медиана трёх прогонов `cargo test` до 1,50 с, после
  1,53 с (1,02×); сам бинарник `cupertino_it`, 11 прогонов, 219 → 227 мс (1,04×). Порог 1,25× не
  достигнут.
- **Доказательства замены корня:** модуль `tester_scenario` в `tests/main.rs` `flui-testing`:
  `a_root_of_the_mounted_type_updates_in_place_and_keeps_its_state`,
  `a_root_of_another_type_replaces_the_tree_and_disposes_its_state`,
  `an_unobserved_tester_replaces_its_root`, `the_end_lets_go_of_the_view_it_could_replace`,
  `a_panic_in_the_replacing_frame_is_the_failure_and_poisons_the_tester` (таблица: рисование
  замены, сброс заменённого состояния). Ручные поломки: замена без перестройки корня-слота —
  падают оба теста `a_root_of_…`, `an_unobserved_tester_replaces_its_root`, тест паники и шесть
  перешедших тестов `flui-cupertino` (два теста, которые проверяют, что ничего не пересоздаётся
  и не перекрашивается, по построению проходят и с ней, как прошли бы и на старом харнесе с
  такой же поломкой `pump_widget`); конец без отпуска вида слота — падает
  `the_end_lets_go_of_the_view_it_could_replace`; кадр замены не в `Frame::report` — падает
  `an_unobserved_tester_replaces_its_root`.
- **Доказательства записи платформы:** модуль `tester_scenario` в `tests/main.rs` `flui-testing`:
  `a_reported_system_preference_reaches_a_reader_at_the_next_pump` (на `Unobserved`),
  `an_applied_motion_policy_reaches_a_reader_at_the_next_pump`,
  `reported_focus_and_visibility_reach_a_lifecycle_listener` (обе глубины),
  `a_platform_write_after_the_end_fails_and_names_the_step` (таблица на четыре записи); doc-тест
  `TestPlatform`. Ручные поломки (запись не доходит до хоста): `set_system_preferences` —
  падают тесты предпочтения и движения и оба перешедших теста акцента `flui-cupertino`;
  `set_motion` — тест движения; `set_window_focused` и `set_window_visible` — тест жизненного
  цикла. Счётчик использований из правил по `packages/flui-cupertino`: 39 → 36 (`theme.rs`
  больше не зовёт `lay_out`). Прогоны (`cargo test --locked`): `-p flui-testing --lib --tests`
  23, 297 и 1 (`scenario_ui`); `-p flui-cupertino --tests` — `cupertino_it` 6, `perf` 3; clippy
  `--all-targets -D warnings` чист у `flui-testing` и `flui-cupertino`; `cargo doc --no-deps -p
  flui-testing` с `-D warnings` чист; `cargo check -p flui --all-targets --features
  testing,material` чист.
- **Доказательства `Node` протокола 0.37:** `flui-protocol`:
  `a_reported_level_selection_or_context_menu_is_written_and_read_back`,
  `a_level_is_outlined_and_a_selection_off_a_selection_role_is_not_normalized`,
  `the_advertised_action_names_are_adr_0080s`, схема `protocol-0.37.json`; `flui-semantics`:
  `a_read_carries_the_heading_level_the_selection_and_the_context_menu`,
  `a_changed_level_or_selection_is_a_change_of_state`, строка `show_context_menu` в
  `every_wire_action_routes_to_a_semantics_action`; `flui-testing`:
  `a_read_reports_a_heading_level_a_selection_of_any_role_and_the_context_menu`; `flui-driver`:
  `a_heading_reads_its_level_from_heading_level_else_level`,
  `an_atspi_heading_reads_its_level_attribute`, новая строка
  `a_selection_roles_toggled_state_the_read_does_not_report_is_no_mismatch`. Ручные поломки в
  `flui-semantics/src/agent.rs`: уровень без `+ 1` — падают тест чтения `flui-semantics`, тест
  `flui-testing` и `the_middle_announces_as_a_level_one_heading`; `show_context_menu` не
  перечислен — тест `flui-semantics`, тест `flui-testing` и
  `long_press_only_button_announces_enabled`; `selected` только у элемента выбора — тест
  `flui-semantics` и тест `flui-testing`; без маршрута `ShowContextMenu` — тест `flui-semantics`;
  без `level` в сравнении `delta.rs` — `a_changed_level_or_selection_is_a_change_of_state`; у
  линий: уровень `HeadingLevel` без `+ 1`, уровень AT-SPI 0 допущен и прежнее правило Android
  (`selected` без `select` — элемент выбора) — каждый свой тест. Счётчик использований из правил
  по `packages/flui-cupertino`: 36 → 32. Прогоны (`cargo test --locked`): `-p flui-protocol
  --all-features --lib --tests` 22 и 72; `-p flui-semantics --lib --tests` 70 и 88; `-p
  flui-driver --lib --tests` 4 и 513; `-p flui-testing --lib --tests` 23, 299 и 1; `-p
  flui-runtime --lib --tests` 177, 1 и 189; `-p flui-app --lib` 153; `-p flui-cupertino
  --all-features --tests` — `cupertino_it` 6, `perf` 3; clippy `--all-targets -D warnings` чист
  у `flui-protocol`, `flui-semantics`, `flui-driver`, `flui-testing` и `flui-cupertino`; под
  `x86_64-pc-windows-msvc` — у `flui-driver` (lib) и `flui-desktop-mcp` (bin и тесты);
  `cargo check -p flui --all-targets --features testing,material` чист.
- **Доказательства переноса тестов реестра кадров:** восемь тестов `flui-cupertino`
  (`activity_indicator.rs`: `ticks_step_once_per_eighth_of_a_second`,
  `unmount_releases_the_controller`, `reduced_motion_keeps_visible_loading_without_continuation`,
  `inactive_loading_stays_visible_and_resumes`; `button.rs`: оба переноса затухания,
  `the_press_fade_follows_the_held_contact_and_a_cancelled_press_restores_it`,
  `a_contactless_activation_runs_the_handler_without_a_fade`) на `Tester`, без нового в
  `flui-testing`; dev-зависимость `flui-animation` у `flui-cupertino` снята (её единственный
  пользователь, `VsyncDriver`, ушёл). Ручные поломки виджета: без `rebind` в
  `did_change_dependencies` индикатора — падают `ticks_step_…` (на 999 мс),
  `unmount_releases_the_controller` (перенесённый индикатор не бежит) и случай `detached`; без
  `rebind` у кнопки — оба переноса затухания (затухание не движется в новом реестре);
  `activate`, который ставит нажатие, — тест бесконтактной активации (причина `Ticker`), оба
  переноса и тест удержанного контакта; `on_tap_cancel` без `hold(false)` — тест удержанного
  контакта (увод за порог). `dispose` индикатора без `controller.dispose()` не роняет ничего:
  `Drop` у `DrivenController` освобождает место сам, поломка эквивалентна. Счётчик использований
  из правил по `packages/flui-cupertino`: 32 → 2 (`lay_out` теста `bottom_tab_bar`; ещё два
  ушли с переписанной документацией `tests/common`). Прогоны (`cargo test --locked`): `-p
  flui-cupertino --tests` — `cupertino_it` 6, `perf` 3; clippy `-p flui-cupertino --all-targets
  -D warnings` чист.
- **Доказательства перехода теста элемента `CupertinoTabBar`:**
  `each_item_is_one_node_its_click_reaches_on_tap` на `Tester`: у каждого элемента — узел роли
  `tab` в узле `tab_list` без детей, `selected` у текущего, `select` через `element.perform_action` с
  `on_tap` доходит до `on_tap(0)`, без него отказан `action_unsupported`, а узел не отключён.
  Ручные поломки: описание элемента с `SemanticsRole::None` вместо `Tab` — тест падает на роли
  (`with on_tap: Home`); ряд с `SemanticsRole::None` вместо `TabList` — тест падает: ничто не
  находится внутри списка вкладок. Счётчик использований из правил по
  `packages/flui-cupertino`: 2 → 0 (`rg -n 'lay_out|LaidOut' packages/flui-cupertino` пуст);
  переэкспорт `flui_testing::widgets::*` в `tests/common` сужен до `SignalProbe`. Прогоны
  (`CARGO_INCREMENTAL=0 cargo test --locked`): `-p flui-cupertino --tests` — `cupertino_it` 6,
  `perf` 3; clippy `-p flui-cupertino --all-targets -D warnings` чист; `cargo fmt -p
  flui-cupertino --check` чист.
- **Доказательства чисел кадра и перехода perf-целей:** модуль `scenario_frame` в
  `tests/main.rs` `flui-testing`:
  `the_frame_counts_the_elements_and_render_objects_of_the_whole_window` (две обёрнутые коробки
  добавляют четыре элемента и два объекта рендера; три коробки дают больше своих: корневые
  области и представление считаются). Ручная поломка: `element_count` читает число объектов
  рендера — тест падает, `(2, 2)` вместо `(4, 2)`. Перенос `control_cost` на тестер не двигает
  ни одного ключа: прогон `FLUI_PERF_BASELINE=check CARGO_PROFILE_DEV_OPT_LEVEL=0
  CARGO_INCREMENTAL=0 cargo test --locked --no-fail-fast --workspace --exclude flui-native
  --features flui/material,flui/cupertino,flui/native --test perf` с `FLUI_PERF_OUT` до
  изменения и после даёт одинаковые записи всех 27 сценариев (`perf` `flui-cupertino` 3,
  `flui-material` 12, `flui-widgets` 22 прошли), базовые файлы не тронуты. Одноразовый зонд в
  `control_cost` (не закоммичен) мерил ту же колонку голых `Text` на тестере и на голом хосте:
  44 100 и 44 086 аллокаций, 156 перераспределений у обоих, 8 591 210 и 8 588 650 живых байт;
  та же куча на тестере подняла `text_bytes` у `raw_button_over_text` с 8 588 до 8 591, и
  проверка упала, поэтому куча осталась на хосте. `rg '\.to_(exist|be_|have_)'` по трём
  `perf.rs` пуст. Прогоны (`CARGO_INCREMENTAL=0`): `cargo test --locked -p flui-testing --tests`
  — 23, 300 и 1; clippy `--all-targets -D warnings` у `flui-testing`, `flui-widgets`,
  `flui-material` и `flui-cupertino` чист; `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps -p
  flui-testing` чист; `cargo fmt --check` этих крейтов чист.
- **Доказательства E2 и E3:** одноразовые модули `e2_probe` и `e3_probe` в
  `crates/flui-widgets/tests/perf.rs`, коммит `5a3adc421` ветки
  `claude/project-thread-5mrv8h-experiments-wip`; следующий коммит их удалил. Прогон:
  `CARGO_INCREMENTAL=0 cargo test --locked -p flui-widgets --test perf -- --nocapture
  --test-threads=1 e2_ e3_`, 19 прошли. Каждый тест печатает таблицу всех ключей по колонкам. В
  E2 это сценарий на `pump_report` или `host.pump`, он же на `Tester<Headless<Unobserved>>`
  (через публичный API и с семантикой, включённой у хоста), на `Observed`, и снова исходный
  сценарий. Первая и последняя колонки равны между собой и числам базовых файлов
  `crates/flui-widgets/perf/baseline/`. Два прогона дали одинаковый вывод. С
  `E2_NO_JOURNAL=1` строка журнала тестера пуста: так рост кучи разложен по причинам. E7:
  `git grep -ow -E '(try_find_by_render_type|find_all_by_render_type|find_by_render_type)' --
  crates packages` даёт 165, `git grep -c` — 164 строки в 54 файлах; классы — по чтению каждого
  места.
- **Доказательства окна `measure` без аллокаций тестера:** модуль `scenario_frame` в
  `tests/main.rs` `flui-testing` (цель ставит `CountingAllocator` глобальным распределителем) —
  `measure_counts_no_allocation_of_the_testers_own_steps` (100 пустых `pump` сохранённой сцены и
  тик `SlideTransition` без сборки: 0 аллокаций, 0 перераспределений, 0 байт) и
  `a_measured_rebuild_costs_the_tester_what_it_costs_a_bare_host` (четыре смены сигнала, каждая
  `pump_for` на два кадра, стоят тестеру столько же, сколько те же кадры `HeadlessHost::pump`).
  С откатом всего исправления падают оба: 403 аллокации, 303 перераспределения, 20 980 байт
  против 0; 150, 13 и 16 272 против 125, 0 и 14 700. С откатом только отчёта кадра
  (`pump_reported_into`, складывание на месте, `last_frame_build_report_into`) падает второй: 133
  аллокации и 15 212 байт против 125 и 14 700. Зонд E2 (`e2_probe` коммита `5a3adc421`,
  наложенный без коммита на ветку исправления, тот же прогон) дал числа строки E2 в
  [design.md](design.md); колонки харнеса равны прогону до исправления и базовым файлам.
  Прогоны (`cargo test --locked`, `CARGO_INCREMENTAL=0`): `-p flui-testing --test
  flui_testing_it` 288 прошли; `-p flui-widgets --test perf` 22, `--test widgets_it` 183;
  `-p flui-view --lib` 39. clippy `--all-targets -D warnings` чист у `flui-view`, `flui-testing`
  и `flui-widgets`, `cargo fmt --all --check` чист.
- **Доказательства строк `HostInput`, `settle` и шаблона:** в `driver_it` `flui-driver` —
  `gesture_conformance::each_gesture_kind_routes_the_same_events_through_the_agent_the_os_lowering_and_the_host_rows`
  (таблица на девять видов жеста; падает, когда `host_input` теряет движения указателя); trybuild
  `scenario_ui` `flui-testing` — `settle_on_a_connection` (падает, когда `settle` и `try_settle`
  требуют только `Target`); `cli_create::generated_counter_project_compiles` `flui-cli` (падает,
  когда `window:` шаблона — окно по умолчанию). Прогоны (`cargo test --locked`, `CARGO_INCREMENTAL=0`):
  `-p flui-driver --test driver_it` 511 прошли; `-p flui-testing --all-features --test
  flui_testing_it --test scenario_ui` 286 и 1; `-p flui-cli -- --skip generated_` 263 и 59,
  `generated_counter_project_compiles` отдельно (581 с). clippy `--all-targets --all-features -D
  warnings` чист у `flui-driver`, `flui-testing` и `flui-cli`.
- **Доказательства жестов, удержанного указателя и глаголов семантики (протокол 0.40):**
  `flui-protocol`: схема `protocol-0.40.json` (у действия прокрутки колеса два необязательных
  свойства, `precision` и `phase`), `every_published_schema_is_additive_to_the_next`;
  `flui-runtime`: `a_trackpad_gesture_lowers_into_a_pan_zoom_and_a_phased_scroll`,
  `a_trackpad_gesture_is_one_trackpad_pointer_of_the_agents_device`,
  `a_trackpad_gesture_left_begun_stays_under_way_until_its_lease_releases`, строка «a wheel that names
  its precision, and a scroll gesture's phases» таблицы
  `each_kind_of_input_lowers_into_the_rows_a_platform_delivers`; `flui-driver`: строки
  `os_scroll_precision` и `os_scroll_phase` таблицы отказов линий ОС,
  `the_android_input_scenario_passes_on_the_headless_target`; `flui-testing`:
  `a_trackpad_gesture_pans_and_zooms_alike_with_and_without_an_agent`,
  `a_wheel_names_its_precision_and_phase_and_scrolls_alike_with_and_without_an_agent`,
  `a_held_pointer_keeps_its_press_between_steps_and_reports_a_sweep_a_frame_apart`,
  `a_semantics_action_reaches_the_handler_an_element_published`,
  `an_audit_passes_only_a_frame_every_named_rule_ran_on_and_found_nothing_in`,
  `an_audit_failure_counts_the_findings_its_report_does_not_list`,
  `a_pen_path_through_points_reports_each_a_frame_apart_and_ends_at_the_last`. Владелец жеста
  (ADR-0410: устройство агента в окне, одно на все аренды окна), `flui-runtime`:
  `the_agents_device_carries_one_scroll_or_trackpad_gesture_at_a_time` (открытая фаза колёсика
  без аренды даёт `LeftHeld` со счётом `gestures`, шаг другого источника `invalid_argument`,
  `Ended` и `Cancelled` закрывают жест, отмена указателя забирает жест перед собой),
  `the_agents_device_carries_one_gesture_across_the_leases_of_a_window` (два источника одной
  аренды водителя и две аренды водителя по очереди: конец аренды забирает её жест, следующая находит устройство свободным),
  `a_gesture_under_way_outlasts_the_windows_idle_latch`,
  `a_release_takes_back_the_gesture_under_way_and_lets_go_the_latest_contact_first`,
  `an_act_cut_short_keeps_what_its_lease_held_before_it`,
  `an_act_cut_short_takes_back_the_scroll_gesture_left_under_way`,
  `an_injection_that_fails_part_of_the_way_says_how_far_it_got`. Сценарий
  `scroll_steps_heard_by_a_listener` (`flui-widgets`, `perf`) строит последовательность один раз
  до окна замера, где раньше собирал её руками на каждом из 30 шагов (три выделения и 77 байт:
  список источников, имя и список действий): выделений 1230 → 1140, байт 441480 → 439170,
  ровно эти 90 и 2310. Сам шаг прокрутки просит у кучи столько же, сколько на `main`: с ручной
  сборкой `main`, возвращённой в окно замера, этот код даёт прежние 441480 и 1230. Дубли,
  которые
  глаголы заменили: источники ввода, собранные в тесте руками (`InputSource::Pointer` и
  `Wheel`), 10 в 9 файлах → 0, среди них `tests/common/contact.rs` у `flui-widgets` с его 17
  пользователями и свои удержанные контакты в пяти файлах `flui-material` и одном
  `flui-cupertino`, теперь на `HeldPointer` и `Gesture`; вызовы
  `connection_mut().call::<ElementPerformAction>` вне контракта самого метода в `flui-runtime`, 10 в
  8 файлах → 0, теперь `Tester::semantics_action`. Счётчик использований из правил: 2492 в
  204 файлах на `main` (`d13674b`) → 2330 в 204. Прогоны (`cargo nextest run --locked`): `-p flui-driver -p
  flui-runtime -p flui-protocol -p flui-testing -p flui-material -p flui-cupertino -p
  flui-widgets` 1750 прошли; clippy `--workspace --all-targets -D warnings` чист.

## Перенос

### TP5. `flui-view` и `flui-rendering`

- **Что:** `Recorder<V>`; `ElementBuildContext` удалён вместе с пунктом «ADR-0243 D2» в
  `docs/gaps.md`; `FrameRun::paint()` вместо `opacity_alpha` и `has_picture_layer`.
- **Проверка:** `rg 'struct Probe(State)?\b' --glob '*.rs'` падает на число `flui-view`; удалённых
  имён 0.
- **Состояние:** сделано. `flui_view::testing::Recorder<V>` — вид с состоянием, который строит `V`
  единственным ребёнком (тем же выделением, так что сборка рекордера не пересобирает ребёнка),
  пишет вызовы жизненного цикла своего элемента (`Record`: `StateCreated`,
  `DependenciesChanged`, `ViewUpdated`, `Built`, `Deactivated`, `Activated`, `Disposed`) в
  `Recording` теста и запускает его хуки `on_create_state`, `on_dependencies_changed` и
  `on_build` с контекстом вызова. На него перешли `Probe` в `writer_source.rs` и
  `inherited_dependency.rs`; чтения через `ElementBuildContext` в `ancestor_finders.rs`,
  `notifications.rs` и `inherited_dependency.rs` (пять мест) идут внутри сборки рекордера, тип
  удалён вместе с пунктом «ADR-0243 D2» и с `BuildOwner::window_handle`, которым пользовался
  только он; проверка «контекст сборки не отдаёт замков» нацелена на `&dyn BuildContext`.
  Проба компиляционного теста `apply_view_has_no_presentation_capabilities.rs` переименована в
  `RebuildInApplyView`: это не наблюдатель, а вид, на котором проверяется отказ. `StateCreations`
  удалён: его два пользователя (`modal_route.rs`, `overlay.rs` в `flui-widgets`) считают
  `Record::StateCreated`. `SignalProbe` и `ProbeRoot` не помечены: у `Recorder` с
  `SharedSignal` нет формы отпущенного сигнала `ProbeSignals::released`, в который пишут тесты
  обратных вызовов `flui-widgets` и `flui-cupertino` (запись в `docs/gaps.md`).
  `FrameRun::paint()` отдаёт `FramePaint` последнего кадра: `opacities()` (альфа каждого слоя
  прозрачности в прямом порядке) и `pictures()` (число слоёв картинок), через обходчики кита
  слоёв `opacity_alphas` и `picture_count`, которые заменили `first_opacity_alpha` и
  `has_picture_layer`; `opacity_alpha` и `has_picture_layer` у `FrameRun` удалены, их 11 мест в
  `render_object_harness` сверяют весь список альф, а не первую, четыре места
  `first_opacity_alpha` (`retained_boundary_layers`, `effect_descriptor_poison`,
  `composited_layer_update_readback`) и рукописные обходчики `animation_pipeline` перешли на
  новые. Изменения `flui-layer` и `flui-rendering` — только фича `testing` и тесты.
  Доказательства: `rg 'struct Probe(State)?\b' --glob '*.rs'` — 26 → 20 (шесть строк
  `flui-view`); удалённых имён в коде 0. Из ADR `ElementBuildContext` называют только
  датированные записи «What a prototype showed (2026-09-26)» в ADR-0084 и ADR-0085: они
  записывают, что прототип показал тогда, и не переписываются. ADR-0074 §5.2, ADR-0085 §2 и его
  Verification не предписывали эту форму, а описывали код, поэтому переписаны на
  `LiveBuildContext` со строкой `Revised:` (правило пары `Supersedes`/`Superseded-by` выше — для
  ADR, который предписывает убираемую форму). ADR-0400 называет `StateCreations` и `ProbeRoot`
  как формы, которые заменяет `Recorder`. `cargo test --locked --tests` зелёный: `flui-view`
  (`--features testing`: 39 + 1 + 107, с trybuild), `flui-layer` (44 + 26),
  `flui-rendering` (41, `rendering_it` 105 + 1 пропуск, `compile_fail`, `trace_allocation`,
  `transform_allocations`), `flui-objects` (10 + 37), в `flui-widgets` таблицы
  `navigator_and_overlay` и `navigation_teardown`; `cargo check -p flui --test facade_it`;
  clippy `-D warnings` по каждому крейту, `cargo doc -D warnings` для `flui-view`,
  `flui-layer`, `flui-rendering`, `flui-testing`. Намеренная поломка: без записи `Disposed`
  или при обновлении с новым ребёнком (проверка тождества ребёнка) падает
  `recorder::a_recorder_records_each_lifecycle_call_and_runs_its_hooks`; `opacities()`,
  отдающий пустой список, роняет три семейства `render_object_harness`, `pictures()`, равный
  нулю, — два; без `self.hooks = …` в `did_update_view` падает
  `recorder::an_updated_recorder_records_into_the_new_recording_with_the_new_hooks`; обходчики
  `opacity_alphas` (только первая альфа, обратный порядок) и `picture_count` (есть ли картинка)
  роняют `inspect::the_walkers_read_every_opacity_in_pre_order_and_count_every_picture`;
  `try_pump`, оставляющий дерево прошлого кадра, роняет
  `effect_descriptor_poison::a_failed_frame_reads_as_a_frame_that_painted_nothing`.

### TP5a. Чтения кадра на уровне рендера и контракты каждого типа

- **Цели.** Тест объекта рендера и сценарий виджета над ним пишутся одним словарём: `only`,
  `render_all`, `read_all`, `geometry`, `read`, `draw_list`, `draw_commands` на прогоне
  `RenderTester` с теми же именами и тем же отбором по `TypeId`, что у `Frame`, реализация
  отбора одна. Команда рисования сверяется по `DrawOp`, а не по её печатной строке. Свойство,
  которое есть у каждого типа, держит один тест над таблицей `ROWS`, а не строка на тип: новый
  тип получает его строкой таблицы. Сравнение: `flutter_test` даёт `paints` (язык образцов над
  `MockCanvas`) и `tester.renderObject<T>()` только на уровне виджета, Compose читает геометрию
  через семантику; общих контрактов на каждый `RenderObject` нет ни там, ни там.
- **Что.** `flui_rendering::testing::frame`: `RenderReads` (на каждом `Probe`),
  `RenderGeometry`, `DrawList` с `count`, `position`, `clips`, `rects`, `texts`, `colors`;
  `FrameRun::draw_list()` и `draw_commands(at)`. `flui_testing::Frame` читает через тот же
  модуль. Строковый API (`display_commands`, `assert_paints_any`, `DrawKind`,
  `DrawCommandSummary`, `collect_commands`, `commands_of`, `assert_any`) удалён, его 47 мест
  переведены. `harness/frame_contracts.rs`: три контракта над `ROWS` под двумя ограничениями.
- **Проверка:** `rg 'display_commands|DrawKind|collect_commands' --glob '*.rs'` пусто;
  `cargo nextest run -p flui-objects -E 'test(/frame_contracts::/)'`.
- **Состояние:** сделано. Контракт попадания нашёл дефект: `PipelineOwner::transform_to` ставил
  поддерево `RenderFollowerLayer` туда, где оно разложено, а проверка попадания и
  `presented_placement` туда, куда его ставит лидер. Исправлено в `transform_to`, держит
  `presented_placement::a_box_under_a_follower_maps_into_the_root_where_it_is_presented` (без
  правки падает: «mapped to (40, 0), presented at (30, 10)»). Исключение одно, с причиной в
  файле: `RenderHitSlop` отвечает за пределами своего бокса. Контракт раскладки не сравнивает
  узлы, которые первая раскладка не раскладывала: ленивый сливер держит геометрию ребёнка,
  разложенного под другими ограничениями, пока не разложит его снова (`RenderSliverGrid`).
  Чтения снимка по имени вида (`find_by_kind("RenderX")` с `get::<T>("поле")`, 25 мест в
  harness) оставлены: они проверяют сам `inspect`, а не геометрию.
- **Не сделано.** Строки harness остаются `fn harness_*` в семействах с текстовым сторожем:
  это дизайн W1 спеки `render-object-coverage`, файл правят её открытые PR. Перестройка в
  обычные `#[test]` ждёт решения владельца.

### TP6–TP8. `flui-material`

- **Что:** 42 файла `tests/` тремя PR по областям; счётчик из правил по крейту до переноса —
  640 (из них 22 — причины `#[expect(deprecated)]` на строках `mod` в `tests/main.rs`, 8 —
  модульный тест `ink_well` в `src/ink_well.rs`, 1 — `src/scaffold_messenger.rs`, 1 — документ
  `tests/common/mod.rs`). Область файла считает и строку его `mod` в `tests/main.rs`.
  - **TP6. Кнопки и элементы выбора** (7 файлов, 76 мест и 4 строки `mod`):
    `elevated_button.rs`, `icon_button.rs`, `floating_action_button.rs`, `checkbox.rs`,
    `switch.rs`, `radio.rs`, `chip.rs`.
  - **TP7. Поверхности и чернила, списки, поля ввода, тема, прогресс, значки** (20 файлов,
    242 места, 9 строк `mod` и 8 мест в `src/ink_well.rs`): `material.rs`, `card.rs`,
    `divider.rs`, `ink_well.rs`, `ink_ripple.rs`, `list_tile.rs`, `data_table.rs`,
    `carousel_view.rs`, `text_field.rs`, `text_form_field.rs`, `input_decorator.rs`,
    `child_form.rs`, `theme.rs`, `theme_fields.rs`, `rebuild_exactness.rs`,
    `progress_indicator.rs`, `progress_variants.rs`, `icon_face.rs`, `animated_icons.rs`,
    `animated_icon_data.rs`. Чернила здесь, а не в TP6: `InkWell` и `InkRipple` рисуют на
    контроллере чернил `Material`, и их тесты — самые большие в крейте после `drawer.rs`.
  - **TP8. Навигация, диалоги, приложение и каркас, переходы** (15 файлов, 290 мест, 9 строк
    `mod` и 1 место в `src/scaffold_messenger.rs`): `navigation_bar.rs`, `tabs.rs`,
    `tab_bar_view.rs`, `gesture_alternatives.rs`, `drawer.rs`, `dialog.rs`, `show_dialog.rs`,
    `snack_bar.rs`, `material_app.rs`, `scaffold.rs`, `app_bar.rs`, `sliver_app_bar.rs`,
    `flexible_space_bar.rs`, `page_transitions.rs`, `open_container.rs`.
- **Проверка в каждом:** nextest; счётчик использований по области равен числу мест, ждущих чтения, которое названо в документе их теста (как у пилота TP4); perf по правилу E2.
- **Состояние TP6:** сделано. Семь файлов перешли на `flui_testing::scenario::Tester` целиком:
  `a_toggle_cross_fades_to_its_selected_icon` читает `RenderAnimatedOpacity::opacity` каждой из
  двух иконок посреди перехода через `Frame::read_all` и не несёт `#[expect(deprecated)]`.
  Корневых областей тесты не оборачивают (`MediaQuery` и `VsyncScope` убраны, анимации `Switch` и
  `IconButton` идут по часам кадров окна), каждый кончается `t.finish()`, и аудит конца не
  находит безымянного элемента управления. Элементы управления названы так, как их называет
  приложение: `Semantics::new().label(…)` вокруг `Switch`, `Radio` и `Checkbox` называет
  собственный узел элемента (ADR-0407), и тесты находят его по этому имени
  (`find::text`); строителей, задающих только имя, у этих элементов нет (ADR-0407 §2). В
  `material_controls_publish_their_identifier` переключатели обёрнуты меткой, и их
  идентификатор остаётся на общем с меткой узле (ADR-0407 §3). Аудит конца отказал безымянной
  кнопке удаления чипа — дефект виджета со своей строкой `### Fixed`: кнопка своя у чипа,
  `Semantics` приложения её не называет, а Flutter 3.50.1 называет её
  `MaterialLocalizations.deleteButtonTooltip`. Теперь её имя — локализованный текст
  `WidgetsLocalizations::delete_button_tooltip` (новый обязательный метод, «Delete» у
  `DefaultWidgetsLocalizations`), прочитанный там, где строится иконка удаления, так что вид
  чипа ничего не хранит; `a_chip_names_its_delete_button_from_the_localizations` находит её
  как «Delete» и под немецким делегатом как «Löschen». Ослабленные
  утверждения, каждое записано в документе теста: строки таблицы
  `toggles_and_chips_are_one_node_with_their_state` названы меткой `Semantics` вокруг
  переключателя (чип — своим текстом), клик находит узел по этой метке, а то, что голый
  переключатель не выдумывает метку, читает отдельный
  `a_bare_toggle_invents_no_label_and_the_audit_names_it`: у его узла нет имени, и
  `Tester::try_finish` отдаёт ровно одну находку аудита `Unnamed` на этот узел (`ElementRef`
  окна и узла) и ничего больше; отсутствие клика у
  выключенного переключателя не видно в проводе (переключатель перечисляет `Toggle` при любом
  клике), и строка читает `disabled` и отсутствие `Focus`; состояние радио читается как
  `selected`, а клик выбранного радио не зовёт обработчик (как `onChanged` у Flutter);
  проглоченное нажатие выключенного `Switch` читается как `disabled` и отказ `try_tap`;
  место FAB в `Scaffold` читается как прямоугольник узла кнопки, а не бокс ребёнка раскладки.
- **Доказательства TP6:** счётчик из правил по области 80 (76 мест и 4 строки `mod`) → 0: в семи
  файлах нет ни `lay_out`, ни `LaidOut`, ни старого `Tester`; `SignalProbe` остаётся в одном тесте
  `chip.rs`, его замены нет (см. TP4); по крейту 640 → 560; строк `mod` с причиной
  ADR-0400 в `tests/main.rs` 22 → 18. `cargo test --locked -p flui-material --tests` (heli и
  nextest на машине нет): lib 8, `material_it` 23, `perf` 12 — все зелёные; clippy
  `--all-targets -D warnings` и `cargo fmt --all --check` чистые. E2:
  `FLUI_PERF_BASELINE=check cargo test --locked -p flui-material --test perf` зелёный, и
  перф-сценарии фасада (`--features flui/material,flui/cupertino,flui/native,flui/serde --test
  perf`) зелёные; файлы базовых линий не тронуты: имя кнопки удаления читается из локализаций
  при сборке, и вид чипа не вырос. E1
  измерен на голове до перехода на ADR-0407 (`b22d063fe` против базы `25d85ca7a`), бинарник
  `material_it` по 7 раз попеременно, медиана: при потоках по умолчанию 379 → 359 мс (0,95×),
  при `--test-threads=1` 1 017 → 1 121 мс (1,10×); только функции области (30, одноразовый
  `run_cases`, `--test-threads=1`) ≈ 2,1 → 3,5 мс на функцию (1,65×). Порог 1,25× по бинарнику
  не достигнут. Намеренные поломки на текущей голове, каждая откачена: `next_value` чекбокса
  false→true заменён на false — `tristate_cycle_survives_a_rebuild_between_each_tap`; метка
  удаления чипа, не переданная иконке, — пять тестов `chip`, а чип, только смонтированный и
  законченный, — находкой аудита `Unnamed` на кнопке удаления («this button has no accessible
  name»); локализации, прочитанные мимо окружающего `Localizations` (всегда английское
  «Delete»), — строка «German» теста
  `a_chip_names_its_delete_button_from_the_localizations`; `Switch` контейнером, так что
  метка `Semantics` вокруг него — отдельный узел, — пять тестов `switch`, таблица `checkbox` и
  `named_by_semantics` через конец теста; `IconButton` без `SymbolEffect::replace` —
  `a_toggle_cross_fades_to_its_selected_icon` («one icon at rest»); замена, не рисующая
  уходящую иконку посреди перехода (`fading` всегда ложно в `symbol_effect.rs`), — тот же
  тест («both icons mid-fade: [0.5]»). На голове до перехода, с теми же утверждениями:
  Mixed→false — `indeterminate_tristate_exports_mixed_semantics`; `rtl`, всегда ложный у
  `Switch`, — `a_toggle_is_strictly_between_its_ends_at_half_time_and_mirrored_in_rtl`; FAB
  без темовой высоты — `fab_theme_slot_reaches_the_mounted_materials_color_and_elevation`;
  база наложения выбранной `IconButton` из `on_surface_variant` —
  `a_selected_icon_button_hovers_in_primary`; `Switch`, выдумывающий метку «Switch», —
  `a_bare_toggle_invents_no_label_and_the_audit_names_it` (строки `switch` и
  `switch disabled`: выдуманная метка и конец без находки аудита).
- **Состояние TP7:** сделано. Сначала `children_of` и `nodes_below_window` из `tests/common`
  `flui-cupertino` и `flui-material` переехали в комплект как `flui_testing::scenario::tree`
  (тест `the_tree_reads_name_a_nodes_children_and_every_node_below_the_window_in_order`,
  строка `### Added`). На `flui_testing::scenario::Tester` перешли целиком `material.rs`,
  `card.rs`, `divider.rs`, `child_form.rs`, `theme_fields.rs`, `rebuild_exactness.rs`,
  `icon_face.rs`, `animated_icons.rs`, `list_tile.rs`, `input_decorator.rs`,
  `text_form_field.rs`, `data_table.rs`, `carousel_view.rs` и три модульных теста
  `src/ink_well.rs` (они остались в крейте: им нужен закрытый `InkWell::enabled`);
  в `animated_icon_data.rs` старой обвязки не было. На `lay_out` остались, и документ
  каждого называет недостающее чтение:
  `ink_well::a_well_with_its_painter_attached_follows_its_states_without_rebuilding` (сборки
  кадра, который доставляет событие указателя; `Frame::report` отчитывает кадры последнего
  хода часов тестера; `#[expect(deprecated)]` на нём);
  `text_field::replacing_and_unmounting_the_field_withdraws_its_node_subscription` (ожидающие
  внешние сборки и узел в корневой области фокуса; `#[expect(deprecated)]` на нём),
  `text_field::the_field_carries_its_label_hint_and_error_for_assistive_technology` (у `Node`
  нет placeholder, invalid, required и live), `text_field::the_text_input_reaches_the_text_store`
  (`mount_with_ime` и активное хранилище текста);
  `theme::retained_theme_roles_paint_distinct_numeric_sizing_answers` (точные ответы
  `TextSizing` по профилю на ближайшем `MediaQuery`, а `SystemPreferences` задаёт только
  линейный масштаб); `ink_ripple::a_well_without_a_frame_clock_shows_the_pressed_layer`, случай
  `detached scope` в `progress_indicator::initially_inactive_loading_stays_visible_without_a_percentage`
  и часть «без тикающей области» в `progress_variants::loading_indicator_stands_still` (окно
  тестера всегда ставит свои часы кадров, а отсоединённый `VsyncScope` тест не оборачивает);
  `progress_indicator::indeterminate_bars_follow_the_published_timing` (второй реестр кадров на
  часах своего начала, `VsyncDriver`); `progress_variants::circular_determinate_arcs` (числовое
  значение узла и его максимум). Корневых областей тесты не оборачивают: `MediaQuery` в
  `list_tile` и `VsyncScope` в `animated_icons`, `carousel_view`, `ink_ripple` и `progress_*`
  убраны. Каждый тест кончается `t.finish()`; `finish_unchecked` — только там, где предмет теста
  — работа, идущая, пока виджет смонтирован: неопределённый индикатор, бегущая волна,
  обновление, которое не завершается. Аудит конца назвал два безымянных элемента управления, и
  они названы из окружающих локализаций: `BackButton` — строкой
  `WidgetsLocalizations::back_button_label` («Back», `MaterialLocalizations.backButtonTooltip`
  у Flutter 3.50.1), чекбоксы `DataTable` — `select_all_button_label` у заголовка и
  `select_row_label` у строк (у Flutter они безымянны, `_buildCheckbox`); строка `BackButton` в
  `icon_face` и тесты `data_table` кончаются `t.finish()`, а имена на двух языках читают
  `app_bar::a_back_button_is_named_in_the_ambient_language` и
  `data_table::the_checkboxes_are_named_in_the_ambient_language`. Остальные элементы названы,
  как их называет приложение: колодцы и поля — подписью (`Text`, `InputDecoration::label_text`),
  элементы выбора — меткой `Semantics` вокруг них (ADR-0407). Переформулированные и ослабленные утверждения, каждое в
  документе теста: пустота и число записей реестра кадров (`Vsync::is_empty`, `len`) читаются
  как «ни один тикер не держит окно занятым» (`Settled::ticking`), и зарегистрированный,
  но остановленный контроллер этим не виден (`ink_ripple::a_resting_well_holds_no_state_layer_animation`,
  `progress_*`); замена реестра под паузой в
  `nested_pause_and_policy_changes_retain_visible_loading` убрана (у окна один реестр), а перенос
  в новый реестр и обратно при монтировании остался только в тесте на `lay_out`; ввод идёт
  кадрами окна: касание — шаг движения (16 мс) и нажатие в его конце, и отсчёт после движения
  вычитает `STEP`; долгое нажатие выигрывает в свой срок 500 мс на кадре, а не в конце прыжка
  часов; `pointer_and_keyboard_activation_write_the_owning_signal` читает `[0, 1, 2]` вместо
  `[0, 2]` (кадры касания пересобирают читателя до клавиши); `KeyEventResult::Handled`
  читается как действие клавиши (запись, фокус, `form.validate()`); наличие части мыши у
  колодца — через `RenderInteractive::mouse`; прогон неопределённой полосы,
  начатый сменой корня, якорится на кадре после неё (`t.pump()` вместо `pump_for(ZERO)`, который
  у тестера не играет кадра); `ink_well_a11y_tree_matches_wrappers` сравнивает деревья `Node` с
  перенумерованными id и окном. Усилено: тест тристейта `data_table` проверяет и то, что
  обработчик позван.
- **Доказательства TP7:** счётчик из правил по крейту 560 → 341, по области 259 (242 места, 9
  строк `mod` и 8 мест в `src/ink_well.rs`) → 40, все в тестах, названных выше (`ink_well` 14,
  `text_field` 8, `progress_variants` 7, `progress_indicator` 5, `ink_ripple` 4, `theme` 2);
  строк `mod` с причиной ADR-0400 в `tests/main.rs` 18 → 9. `cargo test --locked -p
  flui-material --tests`: lib 8, `material_it` 23, `perf` 12 — все зелёные; clippy
  `--all-targets -D warnings` и `cargo fmt --check` чистые; `flui-testing` (23, 301, 1, 0) и
  `flui-cupertino` (6, 3) зелёные после переезда чтений дерева. E2: `FLUI_PERF_BASELINE=check
  cargo test --locked -p flui-material --test perf` зелёный, файлы базовых линий не менялись.
  E1: бинарник `material_it` базы `07c4c5cd6` (с уже собранным `scenario::tree`) и головы, запущенный напрямую по 7 раз
  попеременно, медиана: при потоках по умолчанию 384 → 386 мс (1,01×), при
  `--test-threads=1` 1 024 → 1 151 мс (1,12×); порог 1,25× не достигнут. Намеренные поломки,
  каждая откачена: цвет `Material` без цвета из `on_surface` вместо `surface` — тест
  `material`; задержка снятия нажатия `InkWell` 100 → 60 мс — `press_highlight_lasts_its_delay_under_reduced_motion`;
  угасание волны 150 → 200 мс — шесть тестов `ink_ripple`; зазор полосы прогресса 4 → 6 —
  `linear_gap_and_stop` и `circular_determinate_arcs`; цвет `Divider`, не переданный теме, —
  тест `divider`; поле чекбоксов из темы поверх поля виджета — тест поля `data_table`; процент
  «40 %» вместо «40%» — пять тестов прогресса; `InkWell` без `focusable` — дерево доступности и
  фокус по Tab в `ink_well`. Выжила одна: `HitTestBehavior::Translucent` вместо `Opaque` у узла
  `InkWell` — `a_disabled_ink_well_is_disabled_in_every_part` её не видит (утверждение
  перенесено с `lay_out` без изменений); её держит новый
  `ink_well::a_well_is_hit_over_its_whole_box_and_hides_what_is_behind`.
- **Состояние TP8:** сделано. На `flui_testing::scenario::Tester` перешли целиком `dialog.rs`,
  `show_dialog.rs`, `navigation_bar.rs`, `app_bar.rs`, `sliver_app_bar.rs`,
  `flexible_space_bar.rs`, `tab_bar_view.rs` и модульные случаи `src/scaffold_messenger.rs`
  (`mounted_handle` монтирует `Tester` без `VsyncScope`); остальные файлы — кроме тестов ниже. На
  `lay_out` остались, и документ каждого называет недостающее чтение:
  `material_app::two_presentations_resolve_different_themes_simultaneously` и
  `material_app::contrast_selects_authored_themes_in_a_retained_app` (у окна тестера нет яркости
  платформы и смены размера); `scaffold::floating_action_button_floats_above_the_keyboard`
  (у окна нет вставки клавиатуры; `#[expect(deprecated)]` на нём);
  `snack_bar::a_shown_snack_bar_is_announced_as_a_polite_status` (у `Node` нет live);
  `gesture_alternatives::the_end_tabs_have_no_step_beyond_them` и
  `gesture_alternatives::replacing_the_controller_moves_the_pager_and_bar_to_the_new_one`
  (дерево окна не перечисляет custom actions, и тестер их не вызывает), а проверка комплекта
  `assert_gesture_alternatives` сама монтирует субъект на обвязке со своим `PointerScript`;
  `tabs::a_tab_is_one_node_that_takes_its_contents_and_their_actions` (тестер не шлёт действие
  фокуса доступности и не читает менеджер фокуса); `drawer::grabbing_a_closing_drawer_preserves_its_panel`
  (снятие регистрации тикера ящика при размонтировании: `Settled::ticking` видит идущие тикеры,
  а не зарегистрированные) и `drawer::drawer_slides_without_rebuilding_per_frame` (сборки кадра,
  который доставляет движение указателя; без устаревших форм); первый — через помощник модуля
  с `#[expect(deprecated)]`;
  `page_transitions.rs` (два теста) и `open_container.rs` (таблица) целиком — они читают
  альфу, с которой страница и закрытое содержимое композитятся, а `Frame::draw_list` ставит
  команду через слои над ней без их непрозрачности. Строк `mod` с причиной ADR-0400 в
  `tests/main.rs` не осталось. Корневых областей тесты не оборачивают (`MediaQuery` и
  `VsyncScope` убраны; `MediaQuery` осталась только как область одного поддерева, где тест
  уменьшает движение в нём, `GestureArenaScope` — как переопределение настроек жестов внутри
  дерева), навигация идёт через `Router` и `PageHandle`, каждый тест кончается `t.finish()`;
  `try_finish` — там, где тест ловит панику наблюдателя (`snack_bar`, `tabs`) и утверждает, что
  конец пропустил проверки отравленного тестера. Аудит конца ни одного виджета не назвал:
  безымянные элементы названы, как их называет приложение (`TextButton` с `Text` в
  `AlertDialog`, `Semantics(label:)` у значка вкладки без текста и у панели ящика), а
  `BackButton` в `app_bar` находится по имени «Back». Ящик открывается
  кнопкой, которая зовёт `DrawerHandle::open_drawer` (вызов ручки вне хода владельца не
  разрешает `GlobalKey`). Переформулированные и ослабленные утверждения, каждое в документе
  теста: у диалога `show_dialog` не читаются флаг modal и `labelled_by` (у `Node` их нет), читаются
  имя диалога, его заголовок и что тело страницы ушло из дерева; барьер и детектор страницы
  узла не публикуют, и касания по ним идут через `perform` в точку; второе нажатие действия
  снэкбара и вкладки «до пересборки» идёт после кадра и с `GestureOptions::force`; тёмный
  слот `MaterialApp` выбирается `ThemeMode::Dark`, а не яркостью; смена выбора вкладок читается
  в двух окнах (без наблюдателя и с ним), так как окно не включает семантику посреди теста;
  отскок значка `NavigationBar` читается из масштабов команд отрисовки; покой снэкбара —
  `frames_produced == 0` после `pump_for(3 s)`; прогоны, начатые сменой корня или извне,
  якорятся на следующем кадре (`t.pump()`); ввод идёт кадрами окна, так что образцы касания
  идут через кадр (16 мс), и скорость отпускания ящика сверяется со скоростью пальца 15 px за
  кадр (937,5 px/с) вместо 1500 px/с при 10 мс, а положение ящика в кадре отпускания —
  с пройденным пальцем путём, а не с кадром до отпускания (отпускание идёт тем же жестом, что
  и движения);
  `a_display_timer_counts_for_one_entry` доводит выход до конца кадрами окна (`t.settle()`)
  вместо ручного `set_value(0.0)` и запроса кадра.
- **Доказательства TP8:** счётчик из правил по крейту 341 → 97, по области 300 (290 мест, 9
  строк `mod` и 1 место в `src/scaffold_messenger.rs`) → 56, все в тестах, названных выше
  (`drawer` 20, `page_transitions` 9, `open_container` 9, `gesture_alternatives` 7,
  `material_app` 4, `scaffold` 3, `tabs` 2, `snack_bar` 2); строк `mod` с причиной ADR-0400 в
  `tests/main.rs` 9 → 0. `cargo test --locked -p flui-material --tests`: lib 8, `material_it`
  23, `perf` 12 — все зелёные; clippy `--all-targets -D warnings` (`flui-material`,
  `flui-testing`) и `cargo fmt --check` чистые; комплект не менялся. E2:
  `FLUI_PERF_BASELINE=check cargo test --locked -p flui-material --test perf` зелёный, файлы
  базовых линий не менялись. E1: бинарник `material_it` базы `ca72fb771` и головы, запущенный
  напрямую двумя сериями по 7 раз попеременно, медиана: при потоках по умолчанию 463 → 535 мс
  (1,16×) и 457 → 496 мс (1,09×), при `--test-threads=1` 1 342 → 1 595 мс (1,19×) и 1 312 →
  1 441 мс (1,10×); порог 1,25× не достигнут. Намеренные поломки, каждая откачена: действия
  `AlertDialog` не строятся — тест `dialog`; фон `FlexibleSpaceBar` не гаснет —
  `collapsed_background_fades_out_and_parallaxes_up`; `min_extent` делегата `SliverAppBar` +10 —
  `a_pinned_bar_holds_its_collapsed_height_at_deep_scroll` (текущая высота делегата +10 видна
  только тесту `flexible_space_bar`); тело `Scaffold` на 0 вместо высоты панели —
  `body_is_positioned_below_the_app_bar_with_no_padding`; заголовок `AppBar` уровня 2 —
  `the_title_announces_as_a_level_one_heading`; `ThemeMode::Dark` не выбирает тёмную тему —
  четыре теста `material_app`; `show_dialog` с недопускающим барьером — два теста
  `show_dialog`; назначение `NavigationBar` всегда не выбрано —
  `destinations_announce_as_tabs_with_their_selection`; действие снэкбара не закрывает его —
  `action_press_closes_the_snack_bar_and_is_single_fire`; `TabBar` не регистрирует компаньона —
  четыре теста `gesture_alternatives`; левый край индикатора +1 % — девять тестов `tabs` и
  `a_drag_moves_the_position_and_indicator_but_not_the_index`; отпускание пейджера не
  фиксирует страницу — `a_released_drag_commits_the_page_it_settles_on`,
  `a_view_mounted_again_commits_a_released_drag` и проверка `gesture_alternatives`; касание
  скрима не закрывает ящик — `scrim_mounts_when_open_and_a_tap_closes_the_drawer` и
  `drawer_slides_without_rebuilding_per_frame`; таймер показа снэкбара вдвое длиннее — случай
  `a display timer counts for one entry`. Выжили две, и обе теперь держат тесты:
  `page.round()` → `page.floor()` у страницы, которую фиксирует `TabController` при покое
  пейджера, — таблица `a_wheel_pulse_settles_onto_the_committed_page` (импульс колеса на 0,6
  страницы фиксирует следующую), и снятый `failure.retire(self.display.take())` при
  выталкивании записи `ScaffoldMessenger` — `the_pop_of_an_entry_cancels_its_display_timer`.
  Снятая защита от второго таймера в `start_display_timer` роняет
  `a_display_timer_counts_for_one_entry` на сроке второй записи: повторный settle посреди
  отсчёта заводил бы новый таймер и сдвигал срок. `MessengerCore::settle` перечитывает статус
  только после выталкивания записи: запуск таймера статуса не меняет, так что цикл больше не
  держится на защите таймера, и `start_display_timer` ничего не возвращает.


### TP9–TP14. `flui-widgets`

- **Что:** 104 файла шестью PR: раскладка; текст и редактирование; прокрутка и сливеры (с
  `scroll_until_visible` вместо рукописных циклов прокрутки); жесты и ввод; навигация и анимация; фокус,
  семантика и изображения. Рукописные `pump` и `const FRAME` удаляются вместе с файлом.
- **Проверка в каждом:** nextest `-p flui-widgets`; счётчик использований падает на число
  области.
- **Состояние TP9:** сделано. На `flui_testing::scenario::Tester` перешли `wrap.rs`,
  `table.rs`, `composition.rs`, `flex_parent_data.rs`, `custom_multi_child_layout.rs`,
  `parent_data_ancestry.rs`, `layout_builder.rs`, `child_form.rs`, `child_type_swap.rs`,
  `visibility.rs`, `unchanged_child.rs`, `component_child_ordering.rs`, `media_query_fields.rs`
  и часть `stack_positioned.rs` и `directionality_dependency.rs`. Вид монтируется под
  `fixture::Constrain`, дети различаются порядком дерева `Frame::render_all` (общая
  `boxes_under_fixture` снимает коробку фикстуры), тождество объекта рендера — по
  `RenderGeometry::render` через `replace_root`. На `lay_out` остаются тесты, которым тестер не
  даёт чтения: обрезка `Stack` (в контуре слоёв нет прямоугольника обрезки),
  `overflow_probe.rs` (`has_visual_overflow`) и четыре теста `directionality_dependency.rs`,
  которые считают зависимых `Directionality` (`inherited_dependent_count`). Счётчик по
  `crates/flui-widgets`: 2184 в 118 файлах → 2114 в 105; `widgets_it` — 206 из 206.
- **Состояние TP10:** начато. На тестере целиком `toolbar_items.rs` и `text_field_widget.rs`;
  `text.rs` — кроме четырёх тестов с пояснением в документации: рост каждого фрагмента при
  масштабе текста (тестер не читает внутренние размеры), зависимость от `Directionality` (нет
  счёта зависимых), курсор над ссылкой (нет курсора окна), фокус ссылки от вспомогательной
  технологии (нет действия фокуса). В `editable_text_handles.rs` на тестере 15 тестов из 21, в
  `editable_text.rs` 11 из 53 (касание, перетаскивание, двойное касание, пять тестов контакта
  выделения, подсветка выделения, ambient-направление, скрытый текст); нажатие, которое держится
  между шагами, это `flui_testing::scenario::HeldPointer`. На старой форме остались: шесть тестов handles (три,
  где слушатель контроллера паникует во время ввода: тестер не шлёт событие указателя со своим
  временем отсчёта и не принимает панику входа; три про лупу: `Frame::layers` называет только
  виды слоёв, нет чтения тактильной отдачи и выделения текста в дереве доступности),
  `editable_text_platform_selection.rs` (12 из 12) и `editable_text_clipboard.rs` (17 из 17):
  нет хоста ввода/текстового хранилища в `TestWindow`, нет чтения хранилища и событий IME,
  нет буфера обмена и первичного выделения, нет ответа «клавиша поглощена» у `press_keys`
  (`docs/gaps.md`); 42 теста `editable_text.rs` — то же, чтение внутренних размеров
  (`a_field_measures…`) и предков картинки в дереве слоёв. `selection_area_controller.rs` на
  тестере целиком; на тестере частично: `selection_area_input.rs` (остались пять тестов: буфер
  обмена, снятие фокуса у сфокусированного элемента окна, отпускание указателя в точке, которую не
  назвало ни одно движение, и паника приложения, которую шаг не принимает),
  `selection_area_handles.rs` (остались девять: хуки сбоя запроса кадра и отпускания первичного
  выделения, паника приложения через касание, отпускание касания в точке без движения,
  преобразования слоёв, чтение того, запрошен ли кадр у планировщика, и чтение полей
  инспекции объекта отрисовки),
  `selection_area_menu.rs` (остались пять: буфер обмена, действие узла `ShowContextMenu`,
  перестройка `SignalProbe`, границы подложки лупы через преобразования слоёв, тактильные
  щелчки), `selection_menu.rs` (остались девять: буфер обмена, действия узла `Click` и
  `ShowContextMenu`, перестройки `SignalProbe` и паника), `context_menu_area.rs` (остались
  семь: действия узла `ShowContextMenu` и `Click`, фокус по пользовательским действиям узла,
  паника шага, таблица соответствия, которую строит `flui_testing::gesture_alternatives` на
  старой форме); `selection_area.rs` (29 тестов) целиком на старой форме: чтение дерева
  AccessKit и текста узла, действие `SetTextSelection` у узла и чтение первичного выделения
  (`docs/gaps.md`). Счётчик по
  `crates/flui-widgets`: 2114 → 1988 в 102 файлах. Дальше: остаток `editable_text*.rs`.
- **Состояние TP11:** начато. На тестере целиком `lazy_grid.rs` и `scrollbar.rs`; частично
  `page_view.rs`,
  `page_view_events.rs`, `sliver_persistent_header.rs`, `animated_list.rs`, `lazy_list.rs`,
  `carousel.rs`, `nested_scroll.rs`, `refresh_indicator.rs` и `scroll.rs`. Остаются на старой
  форме, каждый с пояснением в документации модуля:
  `page_view.rs` (три теста: ответ менеджера фокуса «клавиша обработана», пользовательские
  действия узла и их отправка), `page_view_events.rs` (два: паника в обратном вызове, которую
  шаг не принимает, и семантическое действие прокрутки), `sliver_persistent_header.rs` (один:
  замена `Vsync` окна и чтение, держит ли реестр место), `animated_list.rs` (остальные тесты, кроме
  `a_duplicate_key_panics_naming_it`, который ничего не монтирует:
  прозрачность строки как произведение прозрачностей над объектом рендера, переопределение
  движения и паника при сбросе элемента), `lazy_list.rs` (один: бюджет проходов полосы и размер
  не размещённого элемента), `carousel.rs` (три: номер элемента в наборе, порядок узлов дерева
  и действие узла, перенос фокуса вспомогательной технологии), `nested_scroll.rs` (колёсико,
  фазы жеста прокрутки с инерцией и действие узла по имени идут через `Tester`:
  `momentum_never_offers_post_fling` играет пан и инерцию как `Wheel::precise().in_phase(..)`, а
  `a_nested_reveal_moves_each_ancestor_in_a_sequence_of_its_own` зовёт
  `Tester::semantics_action` с `ScrollIntoView`; остаются строки с действием прокрутки по
  направлению у узла по его идентификатору, которого нет в `ActionName`
  (`new_wheel_or_assistive_scroll_preempts_handed_off_fling`,
  `reveal_and_assistive_scroll_go_through_the_chain`), с ответом менеджера фокуса на клавишу, с
  перехватом паники по шагам (среди них `an_idle_wheel_sequence_ends_at_its_latch_deadline`) и с
  владельцем платформенного перетаскивания),
  `refresh_indicator.rs` (два: действие узла по идентификатору вместе с менеджером фокуса в
  `refresh_during_refresh_is_refused` и таблица соответствия, которую строит
  `flui_testing::gesture_alternatives`; `a_trackpad_pan_and_its_momentum_never_pull` играет пан
  как `Trackpad`, а инерцию после него как `Wheel` с фазами, потому что у жеста трекпада в
  протоколе нет шага инерции). `scrollbar.rs` на тестере целиком. Перенос показал
  дефект, которого старый стенд не видел: `Bar::did_change_dependencies` не просил рисовальщика
  перерисоваться при смене направления текста; исправлено, и `direction_flips_under_a_kept_bar`
  его держит. Помощники `nested_scroll.rs` (`Probe`, `Seen`, `Device`, `slow`, `settle`,
  `remainder_preset`, `mounted`) живут, пока их используют оставшиеся тесты, `anchored_drag.rs`,
  `collapsing_header.rs`, `refresh_indicator.rs` и подмодули; для тестера добавлены `show`,
  `framed` и модуль `seq` (контакты и колёсико как `ActionSequence`, `drag_stepped` и
  `drag_stepped_with` для проверок между шагами). В `scroll.rs` на старой форме 18 тестов из
  84: узел, каким его читает платформа (диапазон прокрутки, флаг скрытого, предлагаемые
  действия: два теста диапазонов, пять `show_on_screen_*` и два теста чтеца экрана), замена и
  чтение `Vsync` и кадр в момент предыдущего (четыре), второе устройство ввода и его снятие
  (один), колёсико в щелчках и страницах (два), пальцы, лежащие на трекпаде без движения
  (один), и граф сигналов владельца сборки (один). Колёсико с насечками, точное и с фазой жеста
  идёт через `Gesture::wheel` (протокол 0.40). Шаг `perform` играет пакет через кадр после
  вызова, поэтому `phase_less_scroll_latch_expires_on_owner_clock_inactivity` ждёт между пакетами
  на кадр меньше прежнего: расстояние между пакетами осталось `idle - 1 мс` и `idle`. Тестер
  сообщает указатель раз в кадр, а шаги по одному ложатся во
  времени неровно, поэтому мазок, скорость отпускания которого читает тест, играется одним
  шагом через точки на равном расстоянии (`HeldPointer::sweep`, `HeldPointer::flick`); числа таких
  мазков пересчитаны на кадр в 16 мс вместо отсчёта в 8 мс. Недостающие чтения
  названы в записи `lay_out` файла `docs/gaps.md`, среди них инерция после пана трекпада. Строка
  `a_step_that_is_not_finite_reaches_no_participant` держит лишь «шаг не доходит до участника и не
  двигает позицию»: охранники контроллера, владельца и цепочки перекрывают друг друга. Счётчик по
  `crates/flui-widgets`: 1896 в 101 файле → 1734 в 101 («до» снято на базе ветки, `c18189e`: пересчёт
  на коммите прошлой записи даёт 1892 в 100, и `ScrollListener` добавил четыре места на старой
  форме в новом файле). Дальше: остальные файлы прокрутки и
  жестов на старой форме. `dismissible.rs`, `reorderable.rs` и `interactive_viewer.rs` перенесены на `scenario::Tester`.
- **Состояние TP12:** начато. На тестере целиком `hit_slop.rs`, `absorb_pointer.rs` (с контрольным
  случаем: без поглощения тот же тап доходит до детектора), `gesture_detector_advanced.rs`,
  `stream_builder.rs` и `future_builder.rs`; частично `listener.rs` (остались строка о
  пересэмплировании на `HeadlessHost` и модуль `event_context` на `SignalProbe`),
  `touchpad_pan.rs` (пан играется как `Wheel::precise().in_phase(..)`; остался свайп тремя
  пальцами, которого нет у жеста трекпада) и `swipe_actions.rs` (остались две строки: области
  ввода, которые окно сообщает хосту, и паника кадра, которую шаг не возвращает). `first_click.rs`
  остаётся на старой форме целиком: отметку первого клика ставит хост, у `Pointer` её нет.
  Прямоугольник заданного цвета тест находит через `DrawList::rects_of` вместо своего обхода
  команд (`dismissible.rs`, `swipe_actions.rs`, `drawer.rs` в `flui-material`). Счётчик по
  `crates/flui-widgets`: 1620 в 101 файле → 1539 в 96. Вторым шагом на тестер перешли 15 строк
  `gesture_detector.rs` и 6 строк `anchored_drag.rs`; мазок, скорость отпускания которого читает
  строка, играется `HeldPointer::flick`, а квадрат `anchored_drag.rs` находится по цвету через
  `DrawList::rects_of`. На старой форме в `gesture_detector.rs` остались жесты трекпада
  (`PanZoom`, у `Trackpad` нет сессии с поколениями), события с заданным временем отсчёта,
  перестройки `SignalProbe`, подсчёт элементов по типу вида и паника шага; в `anchored_drag.rs`
  действия узла `Increment` и `Decrement`, клавиши через менеджер фокуса, тактильная отдача окна,
  проверка попадания в точке, отменённый контакт, собранный `TouchScript`, и строка о том, что
  слушатель смещения слышит шаг перетаскивания до кадра (шаг тестера проводит кадр). `raw_button.rs`
  (менеджер фокуса и область владельца) и `pointer_vocabulary.rs` (контракты самого словаря
  событий платформы: детенты, страницы, поколения `PanZoom`) остаются на старой форме.
  Счётчик: 1539 → 1462 в 96. Третьим шагом `collapsing_header.rs`: дерево экрана строит одна
  функция, `Screen` монтирует его на тестере, `HostScreen` на старом стенде. На тестере шесть
  строк из девяти: перетаскивания и бросок, колёсико (по щелчку за шаг, высота шапки читается
  после каждого), снимок перетаскивания по точкам (`seq::slow_stepped`), привязка к высоте и
  раскрытие строки под фокусом (`press_keys` с `Shift+Tab`, действия `ScrollIntoView` и `Focus`
  через `Tester::semantics_action`). На старом стенде три: действия узла `ScrollUp` и `ScrollDown`,
  которых нет в `ActionName`, и коэффициент пикселей окна. Счётчик правила не меняется (файл и
  до того называл только `LaidOut` и `mounted`), меняется число строк на тестере.
  Четвёртым шагом `implicit_animations.rs`: 39 строк из 50 на тестере. Строка заменяет корень
  следующей конфигурацией и двигает часы `pump_for`; замена корня не двигает время, а первый
  тик после неё закрепляет начало прогона (`t.pump()` перед отсчётом половины пути, иначе
  `pump_for` дробит первый кадр по `FRAME` и сдвигает начало). Свойство читается из кадра:
  прозрачность и поля контейнера по типу, место и размер по идентификатору `Semantics` через
  `read_all::<RenderSemanticsAnnotations, _>`, матрица преобразования из слоёв новым
  `Frame::transforms`. Попадание указателя проверяется касанием (`tap_at`) и счётчиком у
  каждого ребёнка вместо пути проверки попадания. На старом стенде 11 строк, читающих свой
  реестр анимаций: снялся ли каждый владелец при размонтировании, подмена или усыновление
  реестра на ходу, перенос регистрации через `TickerMode`, число отрисованных кадров. Счётчик:
  1462 → 1405 в 96. `drag_and_drop.rs` остаётся на старом стенде целиком: тестер не читает
  вибрацию, курсор, перетаскивание в ОС и свои действия доступности узла.

  Пятым шагом `motion.rs` целиком (26 строк), `transitions.rs` (13 из 16) и
  `activity_indicator.rs` (6 строк из 16). Ребёнок анимации завёрнут в `Semantics` с
  идентификатором, и его `RenderGeometry::to_window` даёт составное преобразование ступеней над
  ним; матрица ребёнка в пространстве узла перехода читается как обратная матрица узла,
  умноженная на матрицу ребёнка. Перестроения после кадра читает `Frame::report().build`, а
  «анимация ещё идёт» читает `t.freeze_at(Duration::ZERO).ticking()`. Дуга индикатора читается
  из `draw_list()`. Сниженная подвижность ставится `t.platform().set_motion` до замены корня, и
  кадр после замены корня показывает конец. На старом стенде остаются строки, которые ведут
  контроллер на реестре, принадлежащем тесту (счёт владельцев, подмена реестра, конец сессии,
  десять часов виртуального времени, которые тестер прошёл бы по кадрам), версия содержимого
  записанной сцены и источник перерисовки объекта отрисовки. Счётчик: 1405 → 1360 в 95.

### TP15. Цель `perf` в `flui-widgets`

- **Что:** сценарии на `measure` с вводом через `perform`; окно сбора — `flui_perf_collected_window`
  из `flui_testing::perf::measure`, `FRAME` удалён.
- **Проверка:** все 13 файлов под `check` по правилу E2; полный прогон `gh workflow run CI --ref`
  с заданием `perf-gates`, ссылка в теле PR.

### TP16. Доступность и движение

- **Что:** файлы на `a11y` и проверка движения переходят на `Tester::snapshot` и чтение кадра;
  `A11yQuery` удалён; таблицы соответствия уходят за фичу `conformance`.
- **Проверка:** `rg -w A11yQuery --glob '*.rs'` = 0.

### TP17. `HeadlessHost`, `AppRun` и остальные пользователи

- **Что:** около 30 внешних файлов на `HeadlessHost` переходят на `Tester` и `WindowControl`;
  тесты самого хоста в `crates/flui-testing/tests` становятся модульными тестами кита;
  `AppRun: Connection + VirtualClock` над `HeadlessRun`, раннер собирает свою половину
  `Unsettled` (`HostHalf::Complete`), его часы на шве `HostClock`; тесты агента `flui-app` на
  строках уходят к `flui_runtime::agent::Session` в тесты `flui-runtime`; переходят `flui-sdk`,
  `flui-devtools`, `flui-system`, корневые `tests/` (`facade_smoke.rs`,
  `composited_layer_update_readback.rs`, `ui_pass/owner_callbacks.rs` и trybuild-фикстура
  `ui/thread_boundary/owner_state_stays_on_its_thread.rs` со своим `.stderr`), бенчи
  `flui-widgets` и `flui-material`; `HeadlessHost` становится `pub(crate)` (линия `headless`
  драйвера держит его до TP18 через фичу `testing` кита); строка `HeadlessHost` в «Current forms»
  `AGENTS.md`, пункт моста хоста в `docs/gaps.md` и `Superseded-by` в ADR-0083, ADR-0264 и
  ADR-0272 на их части про `HeadlessHost`.
- **Проверка:** `rg -w HeadlessHost --glob '*.rs' --glob '!crates/flui-testing/src/**' --glob '!crates/flui-driver/**' crates packages src tests`
  = 0; `app_run_waits_in_virtual_time`: ожидание в 5 с занимает меньше 100 мс настенного времени.

### TP18. Драйвер и CLI

- **Что:** `Driver` становится `Device: Connection`; `Window`, `ElementLocator`, `Element`,
  `Expect`, `SoftExpect`, `Launch::headless`, `compose.rs` (кроме сборки жеста для пути `os`),
  `scenario.rs`, `steps.rs`, закрытый `trait Connection`, `in_process.rs` и фича `headless`
  удалены; методы только устройства (`perform_via`, `os_tree`, `release_input`, пиксельные
  предикаты) остаются у `Device`; кодек PNG уходит в фичу `codec` `flui-painting` рядом с фичей
  `decode` и её границей размера, метрика и хранилище эталонов в её фичу `pixels`, дорожки,
  трасса и снятие кадров драйвера зовут их, инварианты `pixels::Baselines` и `pixels::codec`
  переезжают из `crates/flui-driver/ARCHITECTURE.md` в `flui-painting`; клиент агента в
  `flui-cli` заменён на `Device`, его пункт в `docs/gaps.md` снят; нативным раннерам, ещё не
  собирающим половину хоста, заводится пункт в `docs/gaps.md` и строка в
  `crates/flui-native/platform-parity.toml`; первый пример с целью `device`, которую ночные
  платформенные прогоны запускают через `each::<Device>`. Спека `flui-driver` правится тем же PR.
- **Проверка:** nextest драйвера, CLI и `flui-painting` с тестом живого агента;
  `rg -w 'ElementLocator|SoftExpect' --glob '*.rs'` и `rg 'Launch::headless' --glob '*.rs'` = 0;
  `cargo heli tree -p flui-driver -e normal` не называет `flui-testing`; compile-fail на `pump_for`
  у `Tester<Device>`; прогон цели `device` на Linux в CI-образе, ссылка в теле PR.

### TP19. Двойники

- **Что:** по одному PR на шов, каждый сначала проверяет импорты переносимого типа: буфер обмена
  и первичное выделение в `flui_interaction::testing`, хаптика, текстовый ввод, `TestSink`,
  двойники окна.
- **Проверка:** каждого удалённого имени 0; набор `flui-native` на Linux; PR называет ручные
  прогоны на Windows и macOS.

## Новые инструменты

Слепок кадра по швам и сверка дерева с пересчётом (`Tester::recompute`) строятся спекой
[layer-verification](../layer-verification/tasks.md) (ADR-0406) поверх `Frame` из TP4 и
держателя снимков из TP20; здесь у них задач нет.

### TP20. Золотые снимки

- **Что:** фича `golden` с швом `golden::Rasterize` (объявлен в `flui_layer::testing`, кит его реэкспортирует: ADR-0400 §6), который реализует фича `testing`
  `flui-engine`, а фича `golden` фасада соединяет их; `goldens.toml` с названным адаптером (имя,
  версия драйвера, версия его компилятора, ширина вектора) и одним потоком растеризатора; цель
  `golden` в `flui-material`, около 30 снимков, шаг в задании `test` рядом с readback на Vulkan,
  который запускает цель отдельным вызовом в один поток, `flui test --goldens`; два снимка
  `.snap` `flui-objects` становятся текстовыми снимками того же держателя (шесть снимков
  сгенерированных файлов `flui-cli` остаются как есть).
- **Опыт:** E5, E10.
- **Проверка:** несовпадение пишет diff; упавший прогон ничего не переснимает; адаптер, который
  отличается от названного, даёт `CannotVerify`; compile-fail на `golden` вне
  `Settled<'_, Headless<_>>`; ссылка на полный прогон в теле PR.

### TP21. Устойчивость

- **Что:** модули `strategy` в китах `flui-foundation`, `flui-painting`, `flui-rendering`; `model`;
  32 блока `proptest!` на общих стратегиях; первые модели на редактировании текста и стеке
  `Router`; та же модель как ночная фаззинг-цель.
- **Проверка:** подложенный дефект воспроизводится по напечатанному зерну и сжимается за 1 024
  прогона.

### TP22. Умолчания и удаление

- **Что:** проверки завершения и аудит `Unnamed` включены по умолчанию; флаги `flui test`;
  `widgets.rs`, `widgets/`, `replay.rs` без `Gesture`, `control_cost.rs` удалены; пункт ADR-0400 в
  `docs/gaps.md` снят, ADR-0400 становится `Implemented`; «Current forms» получает по строке на
  глубину.
- **Опыт:** E9 до включения.
- **Проверка:** счётчик использований из правил = 0, и
  `rg -c 'ADR-0400: moves to Tester' --glob '*.rs'` = 0; те же имена по `book`, `docs/testing.md`,
  `docs/crates.md`, `docs/extending.md`, `crates/flui-testing/README.md`,
  `crates/flui-animation/docs/GUIDE.md`, `crates/flui-native/platform-parity.toml`, каждому
  `ARCHITECTURE.md` и `AGENTS.md` = 0.
