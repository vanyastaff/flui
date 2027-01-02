# testing-platform: задачи

- **Статус:** утверждено владельцем 2026-11-24; состояние каждой задачи в таблице ниже.
- **Дизайн:** [design.md](design.md); требования: [requirements.md](requirements.md); решение:
  [ADR-0400](../../../adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
- **База:** `main` @ `0afed8f`. Числа сняты поиском по именам; перед правкой сверить.
- **Имена:** методы и глаголы `Tester` здесь записаны так, как их решает
  [ADR-0403](../../../adr/ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  (`element.scroll_until_visible`, `audit.screen`, `Tester::snapshot`, `type_text`); `settle`
  и `wait_settled` остаются за ADR-0400. Код носит эти имена с протокола 0.43.

## Статус

| Задача | Что | Статус | Подтверждение |
|--------|-----|--------|---------------|
| ADR-0400 | Решение о тестере над соединением | сделана | принят 2026-11-24, `docs/adr/ADR-0400-*.md` |
| TP1 | Протокол: `Connection`, `CallError::Unanswered`, `ClearedBy`, рост словаря | сделана | `crates/flui-protocol/src/client.rs` (`Connection`), `crates/flui-protocol/src/wait.rs` (`ClearedBy`) |
| TP2 | Рантайм: список причин, ответы на методы, жесты в агенте | сделана | `crates/flui-runtime/tests/main.rs` (модуль `input_lowering`), `crates/flui-runtime/src/agent/dispatch.rs` |
| TP3 | `Tester` на `Connection` | сделана | `crates/flui-testing/tests/{tester_scenario,application_run}.rs`, `tests/fixtures/acceptance_app/testing.rs` |
| TP4 | `Frame`, жесты, `UnobservedWindow`, `measure`; пилот на `flui-cupertino` | сделана | `crates/flui-testing/tests/scenario_frame.rs` (`a_tester_counts_a_frame_as_the_host_under_it_does`, `unobserved_perform_runs_an_owner_turn_to_drain_queued_work`), `scenario_macro.rs`, `scenario_window.rs`; `crates/flui-cupertino` без `lay_out`, `LaidOut`, `HeadlessHost`; `control_cost` остаётся на `HeadlessHost` (TP22) |
| TP5 | `flui-view` и `flui-rendering`: `Recorder<V>`, `FrameRun::paint()` | сделана | `crates/flui-view/tests/recorder.rs` (`a_recorder_records_each_lifecycle_call_and_runs_its_hooks`) |
| TP5a | Чтения кадра на уровне рендера, контракты каждого типа | сделана | `RenderReads`, `crates/flui-objects/tests/render_object_harness.rs` (`harness/frame_contracts.rs`) |
| TP6 | `flui-material`: кнопки и элементы выбора | сделана | `crates/flui-material/tests/{elevated_button,icon_button,floating_action_button,checkbox,switch,radio,chip}.rs` без `lay_out`, `LaidOut`, `HeadlessHost` |
| TP7 | `flui-material`: поверхности, чернила, списки, поля, тема, прогресс | сделана | `crates/flui-material/tests` без `lay_out`, `LaidOut`, `HeadlessHost` |
| TP8 | `flui-material`: навигация, диалоги, приложение, каркас | сделана | `crates/flui-material/tests/{drawer,open_container,page_transitions}.rs` на `scenario::Tester` |
| TP9 | `flui-widgets`: раскладка | сделано | все файлы раскладки на `scenario::Tester`; обрезку читает `Frame::clip_rects`, зависимых `Frame::inherited_dependents` |
| TP10 | `flui-widgets`: текст и редактирование | сделано | `text.rs`, `toolbar_items.rs`, `text_field_widget.rs`, `text_store_kit.rs`, `field_model.rs`, `editing_value.rs`, `form.rs`, `editable_text*.rs`, `selection_area*.rs`, `selection_menu.rs`, `owner_code.rs` на `scenario::Tester`; код владельца, который падает или входит повторно, идёт прямо на `HeadlessHost` (`tests/common/owned_window.rs`) |
| TP11 | `flui-widgets`: прокрутка и сливеры | сделано | `lazy_grid.rs`, `scrollbar.rs`, `scroll.rs`, `page_view*.rs`, `nested_scroll*.rs`, `refresh_indicator.rs`, `reorderable_grid.rs`, `interactive_viewer.rs`, `carousel.rs`, `snap_step.rs`, `list_wheel.rs`, `collapsing_header.rs`, `sliver_persistent_header.rs`, `animated_list.rs` |
| TP12 | `flui-widgets`: жесты и ввод | сделано | `hit_slop.rs`, `absorb_pointer.rs`, `gesture_detector.rs`, `gesture_detector_advanced.rs`, `raw_button.rs`, `first_click.rs`, `pointer_vocabulary.rs`, `drag_and_drop.rs`, `listener.rs`, `touchpad_pan.rs`, `swipe_actions.rs`, `system_gesture_exclusion.rs`, `tap_region.rs`, `anchored_drag.rs`, `reorderable.rs`, `gesture_alternatives.rs`, `context_menu_area.rs`, `dismissible.rs`, `haptics.rs`, `mid_gesture_changes.rs` на `scenario::Tester` |
| TP13 | `flui-widgets`: навигация и анимация | сделано | `motion.rs`, `animated_icon.rs`, `symbol_effect.rs`, `particles.rs`, `page_indicator.rs`, `page_transitions.rs`, `transitions.rs`, `binding_animation.rs`, `frame_partitions.rs`, `implicit_animations.rs`, `animated_size.rs`, навигация (`navigator*.rs`, `router.rs`, `hero*.rs`, `page_route.rs`, `modal_route.rs`, `overlay.rs`, `transition_route.rs`, `back_gesture.rs`), `activity_indicator.rs` на `scenario::Tester` |
| TP14 | `flui-widgets`: фокус, семантика, изображения | сделано | `focus.rs`, `keyboard_focus/`, `keyboard_modifiers.rs`, `shortcuts.rs`, `actions.rs`, `action_outcome.rs`, `semantics.rs`, `collection_semantics.rs`, `screen_reader_reach.rs`, `spoken_language.rs`, `image.rs`, `image_async.rs`, `image_background.rs`, `image_display_size.rs`, `tab_order.rs`, `catalog_disclosure.rs`, `layer_inspection.rs`, `window_chrome.rs` на `scenario::Tester` |
| TP15 | Цель `perf` в `flui-widgets` на `measure` | сделано | `crates/flui-widgets/tests/perf.rs` и `perf/` на `Tester::measure`; `control_cost` и сценарий горячей перезагрузки ведут `HeadlessHost` (запись ADR-0400 в `docs/gaps.md`) |
| TP16 | Доступность и движение, удаление `A11yQuery` | сделано | `flui_testing::{a11y,motion}` и их тесты на `Tester`; `A11yQuery` остаётся: его называет `A11yQueryError`, а запрос идёт к дереву `TestPlatform::accessibility_tree`; таблицы соответствия (`backend_conformance`, `close_conformance`, `ownership`, `text_store_kit`, `window_conformance`) вынесены за фичу `conformance` в `flui-testing` |
| TP17 | `HeadlessHost`, `AppRun` и остальные пользователи | частично | `AppRun` в `crates/flui-app/src/testing/app_run.rs`, его сценарии `crates/flui-app/tests/app_run.rs`, доступ `flui::testing::app`; каталоги, `flui-sdk`, `flui-devtools` и корневые тесты на `Tester`, кроме названных в записи ADR-0400 в `docs/gaps.md`; `HeadlessHost` остаётся публичным стендом среды и контрактов платформы (`flui-runtime`, `flui-native`, `flui-system`, тесты нескольких окон); нет: половины хоста в `UnsettledCauses` раннера (что он добавит: фоновую работу приложения, которую сейчас `wait.settled` не ждёт) |
| TP18 | Драйвер и CLI: `Driver` как соединение, удаление `Element` | сделано | клиент агента в `flui-cli` удалён, команды зовут `flui_driver::Driver` (`rg agent::client crates/flui-cli` пуст); `Tester::attach` над `Driver` и список на все цели: `crates/flui-driver/tests/device.rs` (`every_scenario_runs_over_the_drivers_connection`), `x11_desktop.rs` (`one_list_of_scenarios_runs_in_the_window_and_through_the_x_server`); тест из записанной сессии пишется сценарием `Tester` (`trace_generated`, `trace_generated_mounted`); `expect`, `expect_soft`, `Element` и `ElementLocator` удалены, действие в окне шлёт `Window::act`, `element.perform_action` ждёт свой элемент в приложении; `Launch::headless`, `Window` и имя `Driver` остаются (ADR-0400 §1); сценарии на дорожках Windows, macOS, Android, iOS и Chrome через `each`: `docs/gaps.md`, ADR-0400 |
| TP19 | Двойники по швам | частично | приёмник кадров в `flui_runtime::testing` один (`ScriptedSink`, `HeadlessSink` остаётся поверхностью окна); буфер обмена и первичное выделение в `flui_interaction::testing` (`ScriptedClipboard`, `ScriptedPrimarySelection`), хаптика и текстовый ввод в `flui_platform::testing` (`FakeHaptics`, `RecordingTextStoreHost`); осталось: двойники окна (`window_handler`) |
| TP20 | Золотые снимки | частично | `crates/flui-painting/src/pixels/{golden,run}.rs`, шов `flui_layer::testing::Rasterize`, `StillFrame::golden` и `StillFrame::screenshot`, цели `golden` `flui-engine` и фасада (`tests/golden.rs`) с шагом CI; `flui test --goldens` и `--bless` (`crates/flui-cli/tests/cli_test_goldens.rs`); каталог Material (12 листов) и Cupertino (3) в двух темах в цели фасада (`tests/material_sheets.rs`, `tests/cupertino_sheets.rs`); нет: опыты E5 и E10 |
| TP21 | Устойчивость: `strategy`, модели, `proptest!` | частично | модель редактирования текста `crates/flui-widgets/tests/editing_model.rs` (без композиции: она в модели поля ввода) и модель стека `Router` с оболочками, всплывающими окнами, охраной переходов и блокировщиками `crates/flui-widgets/tests/router_model.rs`, модель вкладок `Branches` `crates/flui-widgets/tests/branches_model.rs`, модель ленивых списков и сетки `crates/flui-widgets/tests/list_model.rs`, модель вложенных `GestureDetector` `crates/flui-widgets/tests/gesture_model.rs`, модель поля ввода между методом ввода, клавишами и приложением `crates/flui-widgets/tests/field_model.rs`, модель дерева фокуса `crates/flui-interaction/tests/focus_model.rs`, модель перетаскивания между карточками и приёмниками `crates/flui-widgets/tests/drag_model.rs`, модель списка с перестановкой строк `crates/flui-widgets/tests/reorder_model.rs`, модель выделения текста `crates/flui-widgets/tests/selection_model.rs`, модель страниц `PageView` `crates/flui-widgets/tests/pages_model.rs` и модель вкладок `crates/flui-material/tests/tabs_model.rs`; все двенадцать и журнал композиции ночью проходят в 64 раза больше сценариев (задание `models` в `fuzz.yml`); модуль `strategy` в ките `flui-rendering` (ограничения бокса; три контракта каждого типа на случайных ограничениях, `any_constraints.rs`); в китах `flui-foundation` и `flui-painting` модуля нет, пока его некому использовать; общего типажа `Model` не будет: то, что у тринадцати моделей общее, уже держит `flui_foundation::testing::goals` |
| TP22 | Умолчания и удаление старых форм | частично | `flui_testing::widgets` (`lay_out`, `LaidOut`, `Harness`) удалён: `rg "flui_testing::widgets" crates src tests` пуст; `control_cost.rs` остаётся на `HeadlessHost`: память тестера попала бы в цену строки; нет: `replay.rs` без `PointerScript`, пока у `Gesture` нет событий чаще кадра |

Разделы и подтверждения сделанных задач лежат в этом файле на коммите 0afed8f:
https://github.com/vanyastaff/flui/blob/0afed8f2c168909e9a0a9becab176b2778480a87/docs/plans/specs/testing-platform/tasks.md

## Правила исполнения

- Задача = ветка = PR, проверки по `AGENTS.md`: «Checking a change», «Before each push»,
  «Before a merge».
- Каждый PR правит документы, которые он меняет: `docs/testing.md`,
  `crates/flui-testing/ARCHITECTURE.md`, `crates/flui-testing/README.md`,
  `book/src/cookbook/testing.md`, строку «Current forms» в `AGENTS.md` той формы, которую он меняет,
  записи `docs/gaps.md`, факт которых он меняет (каждая задача ниже называет свои), и добавляет
  фрагмент `changelog.d/`. Принятый ADR, который предписывает убираемую форму (например,
  ADR-0083, ADR-0264, ADR-0272), получает в том же PR пару `Supersedes` /
  `Superseded-by` на ту часть, которую PR меняет; его тело не переписывается.
- Старые формы, которые уходят: `lay_out` и все `lay_out_*`, `LaidOut`, `Harness`,
  `harness::mount*`, `dispatch_pointer_*`, `PointerScript` и его четыре построителя,
  `find_by_render_type` и его `try_`/`find_all_` формы, `A11yQuery`, `ProbeRoot`,
  `HeadlessSink`, `pump_report`.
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
- TP18, TP20 и TP21 трогают `flui-rendering`, `flui-painting` и `flui-engine`, которые
  `AGENTS.md` открывает пунктам `docs/gaps.md`, исправлениям дефектов и ADR: эти задачи меняют
  лишь фичу `testing` или новые фичи тестовой поддержки и тесты крейта, и каждая ждёт решения
  координатора о том, что это не изменение конвейера, прежде чем начаться.

## Осталось сделать

### TP3. `Tester` на `Connection`

- **Сделано:** старый `Tester`, его `find` и набор удалены, новый в корне `flui::testing`.
- **Проверка:** `rg '\.to_(exist|be_|have_)' crates packages src tests book`
  = 0; остальные строки проверки TP3 держат тесты в
  `crates/flui-testing/tests/tester_scenario.rs` и trybuild `scenario_ui`.

### TP4. Остаток

- **Осталось:**
  - пометить `#[deprecated(note = "use …")]` остальные старые формы списка правил по мере
    постройки их замены: `lay_out` и `LaidOut`, `Harness` и `harness::mount*`,
    `dispatch_pointer_*` и `PointerScript`, `A11yQuery`, `SignalProbe` и `ProbeRoot`,
    `HeadlessSink`; недостающие чтения названы в записи ADR-0400 в
    `docs/gaps.md`;
  - `flui_testing::control_cost` мерит кучу на голом `HeadlessHost`: на тестере `text_bytes` у
    `raw_button_over_text` растёт с 8 588 до 8 591, и сдвиг базового файла решает владелец;
  - ни одна perf-цель не перешла на `Tester::measure` (TP15);
  - не закреплён тестом ход владельца в конце `perform` у `UnobservedWindow`.
- **Проверка:** счётчик использований из правил по `crates/flui-cupertino` = 0 (держится);
  `FLUI_PERF_BASELINE=check` по правилу E2.

### TP6–TP8. `flui-material`

- **Проверка:** nextest `-p flui-material`; счётчик использований из правил по крейту = 0
  (держится); perf по правилу E2.
- Проверка жестов без замены (`flui_testing::gesture_alternatives`) ведёт каждый путь на своём
  `Tester` и берёт жест как `ActionSequence` (держится `crates/flui-testing/tests/gesture_alternatives.rs`).

### TP9–TP14. `flui-widgets`: остаток

- **Проверка в каждом:** nextest `-p flui-widgets`; счётчик использований падает на число
  области. Рукописные `pump` и `const FRAME` удаляются вместе с файлом.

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
  `UnsettledCauses` (`HostHalf::Complete`), его часы на шве `HostClock`; тесты агента `flui-app` на
  строках уходят к `flui_runtime::agent::Session` в тесты `flui-runtime`; переходят `flui-sdk`,
  `flui-devtools`, `flui-system`, корневые `tests/` (`facade_smoke.rs`,
  `composited_layer_update_readback.rs`, `ui_pass/owner_callbacks.rs`), бенчи
  `flui-widgets` и `flui-material`. `HeadlessHost` остаётся публичным: на нём стоят тесты
  контрактов ниже виджета (`flui-runtime`, `flui-native`, `flui-system`) и нескольких окон
  одной среды, а `Tester` со вторым окном повторял бы `AppRun`.
- **Проверка:** `rg -lw HeadlessHost crates/flui-widgets/tests packages` называет только файлы из
  записи ADR-0400 в `docs/gaps.md`; `app_run_waits_in_virtual_time`: ожидание в 5 с занимает
  меньше 100 мс настенного времени.

### TP18. Драйвер и CLI

- **Что:** `Driver` реализует `Connection`; `Element`, `ElementLocator`, `expect` и `expect_soft`
  удалены, сценарии драйвера идут через `Tester`; команды `flui-cli`, которые говорили своим
  клиентом, зовут `Driver`.
- **Остаётся нарочно:** имя `Driver` (переименование ничего не даёт), чтения окна (`window.rs`),
  `compose.rs` (его зовут CLI, MCP и путь `os`), запуск в памяти (`Launch::headless`, фича
  `headless`, `in_process.rs`): исследование приложения и тесты, которые оно пишет, запускают
  приложение десятки раз на виртуальных часах. Кодек PNG и метрика остаются в драйвере, пока у
  них один потребитель.
- **Ушло в `docs/gaps.md` (ADR-0400):** список `scenarios!` на дорожках Windows, macOS, Android,
  iOS и Chrome и цель `device` у пакета с примером.
- **Проверка:** nextest драйвера и CLI с тестом живого агента; `rg expect_soft crates/flui-driver/src`
  пуст.

### TP19. Двойники

- **Что:** по одному PR на шов, каждый сначала проверяет импорты переносимого типа: буфер обмена
  и первичное выделение в `flui_interaction::testing`, хаптика, текстовый ввод, `HeadlessSink` на `ScriptedSink`,
  двойники окна.
- **Проверка:** каждого удалённого имени 0; набор `flui-native` на Linux; PR называет ручные
  прогоны на Windows и macOS.

### TP20. Золотые снимки

- **Построено:** хранилище и метрика эталонов `crates/flui-painting/src/pixels/golden.rs`,
  цель `golden` `flui-engine` с `crates/flui-engine/tests/goldens/goldens.toml`.
  Шов `golden::Rasterize` (ADR-0400 §6), `StillFrame::golden`, `flui test --goldens` и `--bless`,
  шаг CI. 30 снимков каталогов Material и Cupertino листами в цели `golden` фасада: отдельная цель
  каталога требовала бы движка в его dev-зависимостях, а фасад их уже соединяет.
- **Сделано:** два снимка `flui-objects` стоят текстом в самих тестах (снимки файлов, которые пишет `flui-cli`, остаются).
- **Опыт:** E5, E10.
- **Проверка:** несовпадение пишет diff; упавший прогон ничего не переснимает; адаптер, который
  отличается от названного, даёт `CannotVerify`; compile-fail на `golden` вне
  `StillFrame<'_, Headless<_>>`; ссылка на полный прогон в теле PR.

### TP21. Устойчивость

- **Что:** модули `strategy` в китах `flui-foundation`, `flui-painting`, `flui-rendering`;
  32 блока `proptest!` на общих стратегиях; первые модели на редактировании текста и стеке
  `Router`; ночью те же модели проходят в 64 раза больше сценариев.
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
