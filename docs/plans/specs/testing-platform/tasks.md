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
| TP3 | `Tester` на `Connection` | частично | ядро #3189: `crates/flui-testing/tests/tester_scenario.rs` (`a_read_leaves_the_frame_number_unchanged`); нет: `tests/fixtures/acceptance_app/testing.rs`, `crates/flui-testing/tests/tester.rs` на старом `Tester` |
| TP4 | `Frame`, жесты, `Unobserved`, `measure`; пилот на `flui-cupertino` | частично | `crates/flui-testing/tests/scenario_frame.rs` (`measure_unobserved_matches_pump_report`), `scenario_macro.rs`, `scenario_window.rs`; `crates/flui-cupertino` без `lay_out`, `LaidOut`, `HeadlessHost`; нет: пометки остальных старых форм, `control_cost` на тестере |
| TP5 | `flui-view` и `flui-rendering`: `Recorder<V>`, `FrameRun::paint()` | сделана | `crates/flui-view/tests/recorder.rs` (`a_recorder_records_each_lifecycle_call_and_runs_its_hooks`) |
| TP5a | Чтения кадра на уровне рендера, контракты каждого типа | сделана | `RenderReads`, `crates/flui-objects/tests/render_object_harness.rs` (`harness/frame_contracts.rs`) |
| TP6 | `flui-material`: кнопки и элементы выбора | сделана | `crates/flui-material/tests/{elevated_button,icon_button,floating_action_button,checkbox,switch,radio,chip}.rs` без `lay_out`, `LaidOut`, `HeadlessHost` |
| TP7 | `flui-material`: поверхности, чернила, списки, поля, тема, прогресс | частично | остальные файлы на `scenario::Tester`; нет: тесты в `ink_well.rs`, `ink_ripple.rs`, `text_field.rs`, `theme.rs`, `progress_indicator.rs`, `progress_variants.rs` |
| TP8 | `flui-material`: навигация, диалоги, приложение, каркас | частично | `dialog.rs`, `show_dialog.rs`, `navigation_bar.rs` и др. на `scenario::Tester`; нет: тесты в `drawer.rs`, `gesture_alternatives.rs`, `material_app.rs`, `open_container.rs`, `page_transitions.rs`, `scaffold.rs`, `snack_bar.rs`, `tabs.rs` |
| TP9 | `flui-widgets`: раскладка | частично | `wrap.rs`, `table.rs`, `composition.rs`, `layout_builder.rs` на `scenario::Tester`; нет: часть `stack_positioned.rs`, `overflow_probe.rs`, `directionality_dependency.rs` |
| TP10 | `flui-widgets`: текст и редактирование | частично | `text.rs`, `toolbar_items.rs`, `text_field_widget.rs`, `selection_area_controller.rs` на `scenario::Tester`; нет: остаток `editable_text*.rs`, `selection_area*.rs`, `selection_menu.rs`, `context_menu_area.rs` |
| TP11 | `flui-widgets`: прокрутка и сливеры | частично | `lazy_grid.rs`, `scrollbar.rs`, часть `scroll.rs`, `page_view.rs`, `nested_scroll.rs`; нет: остаток этих файлов и `reorderable_grid.rs`, `interactive_viewer.rs` и др. |
| TP12 | `flui-widgets`: жесты и ввод | частично | `hit_slop.rs`, `absorb_pointer.rs`, `gesture_detector_advanced.rs`; нет: остаток `gesture_detector.rs`, `raw_button.rs`, `first_click.rs`, `pointer_vocabulary.rs`, `drag_and_drop.rs`, `listener.rs`, `touchpad_pan.rs`, `swipe_actions.rs` |
| TP13 | `flui-widgets`: навигация и анимация | частично | `motion.rs` целиком, часть `implicit_animations.rs`, `transitions.rs`, `activity_indicator.rs` на `scenario::Tester`; нет: навигация (`navigator.rs`, `router.rs`, `hero*.rs`), остаток анимаций |
| TP14 | `flui-widgets`: фокус, семантика, изображения | не начата | `focus.rs`, `semantics.rs`, `image*.rs`, `keyboard_focus/` на `lay_out` |
| TP15 | Цель `perf` в `flui-widgets` на `measure` | не начата | `crates/flui-widgets/tests/perf.rs` держит `const FRAME`, цель не зовёт `Tester::measure` |
| TP16 | Доступность и движение, удаление `A11yQuery` | не начата | `A11yQuery` в `crates/flui-testing/src/a11y.rs` и `tests/a11y_query.rs` |
| TP17 | `HeadlessHost`, `AppRun` и остальные пользователи | частично | `AppRun` в `crates/flui-app/src/testing/app_run.rs`, его сценарии `crates/flui-app/tests/app_run.rs`, доступ `flui::testing::app`; каталоги и `flui-sdk` на `Tester`, кроме названных в записи ADR-0400 в `docs/gaps.md`; `HeadlessHost` остаётся публичным стендом среды и контрактов платформы (`flui-runtime`, `flui-native`, `flui-system`, тесты нескольких окон); нет: половины хоста в `Unsettled` раннера |
| TP18 | Драйвер и CLI: `Device`, удаление `Window`, `Element` | частично | клиент агента в `flui-cli` удалён, команды зовут `flui_driver::Driver` (`rg agent::client crates/flui-cli` пуст); `Tester::attach` над `Driver` и список на все цели: `crates/flui-driver/tests/device.rs` (`every_scenario_runs_over_the_drivers_connection`), `x11_desktop.rs` (`one_list_of_scenarios_runs_in_the_window_and_through_the_x_server`); тест из записанной сессии пишется сценарием `Tester` (`trace_generated`, `trace_generated_mounted`); `expect` и `expect_soft` удалены, общие сценарии драйвера (`tests/scenarios.rs`) идут через `Tester::attach_any`; `Element` и `ElementLocator` удалены, действие в окне шлёт `Window::act`, `element.perform_action` ждёт свой элемент в приложении; нет: в `crates/flui-driver/src` остались чтения окна (`window.rs`) и `compose.rs` (его зовут CLI, MCP и путь `os`, он остаётся), `Launch::headless`, типа `Device` нет |
| TP19 | Двойники по швам | не начата | `ScriptedSink`, `HeadlessSink` и двойники окна на месте |
| TP20 | Золотые снимки | частично | `crates/flui-painting/src/pixels/{golden,run}.rs`, шов `flui_layer::testing::Rasterize`, `Settled::golden` и `Settled::screenshot`, цели `golden` `flui-engine` и фасада (`tests/golden.rs`) с шагом CI; `flui test --goldens` и `--bless` (`crates/flui-cli/tests/cli_test_goldens.rs`); нет: цель `golden` `flui-material`, перенос `.snap` `flui-objects`, опыты E5 и E10 |
| TP21 | Устойчивость: `strategy`, модели, `proptest!` | частично | модель редактирования текста `crates/flui-widgets/tests/editing_model.rs` (без композиции: она в модели поля ввода) и модель стека `Router` с оболочками, всплывающими окнами, охраной переходов и блокировщиками `crates/flui-widgets/tests/router_model.rs`, модель вкладок `Branches` `crates/flui-widgets/tests/branches_model.rs`, модель ленивых списков и сетки `crates/flui-widgets/tests/list_model.rs`, модель вложенных `GestureDetector` `crates/flui-widgets/tests/gesture_model.rs`, модель поля ввода между методом ввода, клавишами и приложением `crates/flui-widgets/tests/field_model.rs`, модель дерева фокуса `crates/flui-interaction/tests/focus_model.rs`, модель перетаскивания между карточками и приёмниками `crates/flui-widgets/tests/drag_model.rs`, модель списка с перестановкой строк `crates/flui-widgets/tests/reorder_model.rs` и модель выделения текста `crates/flui-widgets/tests/selection_model.rs`; все десять и журнал композиции ночью проходят в 64 раза больше сценариев (задание `models` в `fuzz.yml`); модуль `strategy` в ките `flui-rendering` (ограничения бокса; три контракта каждого типа на случайных ограничениях, `any_constraints.rs`); в китах `flui-foundation` и `flui-painting` модуля нет, пока его некому использовать; общего типажа `Model` не будет: то, что у одиннадцати моделей общее, уже держит `flui_foundation::testing::goals` |
| TP22 | Умолчания и удаление старых форм | не начата | `lay_out`, `LaidOut`, `A11yQuery`, `control_cost.rs`, `replay.rs` на месте |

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
  `ScriptedSink`, `HeadlessSink`, `pump_report`; `Window`, `ElementLocator`, `Element`
  драйвера с TP18.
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

- **Осталось:** `tests/fixtures/acceptance_app/testing.rs` (ему нужны закрытие окна,
  перезапуск приложения, чтение дерева виджетов и ввод через метод ввода, которых у `scenario`
  нет) и собственный набор старого `Tester` `crates/flui-testing/tests/tester.rs`, который
  уходит вместе с ним.
- **Проверка:** `rg '\.to_(exist|be_|have_)' crates packages src tests book`
  = 0; остальные строки проверки TP3 держат тесты в
  `crates/flui-testing/tests/tester_scenario.rs` и trybuild `scenario_ui`.

### TP4. Остаток

- **Осталось:**
  - пометить `#[deprecated(note = "use …")]` остальные старые формы списка правил по мере
    постройки их замены: `lay_out` и `LaidOut`, `Harness` и `harness::mount*`,
    `dispatch_pointer_*` и `PointerScript`, `A11yQuery`, `SignalProbe` и `ProbeRoot`,
    `ScriptedSink` и `HeadlessSink`; недостающие чтения названы в записи ADR-0400 в
    `docs/gaps.md`;
  - `flui_testing::control_cost` мерит кучу на голом `HeadlessHost`: на тестере `text_bytes` у
    `raw_button_over_text` растёт с 8 588 до 8 591, и сдвиг базового файла решает владелец;
  - ни одна perf-цель не перешла на `Tester::measure` (TP15);
  - не закреплён тестом ход владельца в конце `perform` у `Unobserved`.
- **Проверка:** счётчик использований из правил по `crates/flui-cupertino` = 0 (держится);
  `FLUI_PERF_BASELINE=check` по правилу E2.

### TP6–TP8. `flui-material`: остаток

- **Проверка:** nextest `-p flui-material`; счётчик использований из правил по крейту равен
  числу мест, ждущих названного чтения; perf по правилу E2.
- **TP7, остались на `lay_out`** (документ каждого теста называет недостающее чтение):
  - `ink_well::a_well_with_its_painter_attached_follows_its_states_without_rebuilding` (сборки
    кадра, который доставляет событие указателя; `Frame::report` отчитывает кадры последнего
    хода часов);
  - `text_field::replacing_and_unmounting_the_field_withdraws_its_node_subscription` (ожидающие
    внешние сборки и узел в корневой области фокуса);
  - `text_field::the_field_carries_its_label_hint_and_error_for_assistive_technology` (у `Node`
    нет placeholder, invalid, required и live);
  - `text_field::the_text_input_reaches_the_text_store` (активное хранилище текста);
  - `theme::retained_theme_roles_paint_distinct_numeric_sizing_answers` (`TextSizing` по
    профилю);
  - `ink_ripple::a_well_without_a_frame_clock_shows_the_pressed_layer`, случай `detached scope`
    в `progress_indicator::initially_inactive_loading_stays_visible_without_a_percentage` и часть
    «без тикающей области» в `progress_variants::loading_indicator_stands_still` (окно
    тестера всегда ставит свои часы кадров);
  - `progress_indicator::indeterminate_bars_follow_the_published_timing` (второй реестр кадров
    на часах своего начала);
  - `progress_variants::circular_determinate_arcs` (числовое значение узла и его максимум).
- **TP8, остались на `lay_out`:**
  - `material_app::two_presentations_resolve_different_themes_simultaneously` и
    `material_app::contrast_selects_authored_themes_in_a_retained_app` (у окна тестера нет
    яркости платформы и смены размера);
  - `snack_bar::a_shown_snack_bar_is_announced_as_a_polite_status` (у `Node` нет live);
  - `gesture_alternatives::the_end_tabs_have_no_step_beyond_them` и
    `gesture_alternatives::replacing_the_controller_moves_the_pager_and_bar_to_the_new_one`
    (тестер не читает и не вызывает custom actions узла);
  - `tabs::a_tab_is_one_node_that_takes_its_contents_and_their_actions` (нет действия фокуса
    доступности и чтения менеджера фокуса);
  - `drawer::grabbing_a_closing_drawer_preserves_its_panel` (снятие регистрации тикера ящика;
    `Settled::ticking` видит идущие тикеры, а не зарегистрированные) и
    `drawer::drawer_slides_without_rebuilding_per_frame` (сборки кадра, который доставляет
    движение указателя);
  - `page_transitions.rs` и `open_container.rs` (альфа, с которой страница и закрытое
    содержимое композитятся: `Frame::draw_list` ставит команду через слои без их
    непрозрачности).

### TP9–TP14. `flui-widgets`: остаток

- **Проверка в каждом:** nextest `-p flui-widgets`; счётчик использований падает на число
  области. Рукописные `pump` и `const FRAME` удаляются вместе с файлом.
- **TP9, остались на `lay_out`:** обрезка `Stack` в `stack_positioned.rs` (в контуре слоёв нет
  прямоугольника обрезки), `overflow_probe.rs` (`has_visual_overflow`), четыре теста
  `directionality_dependency.rs`, которые считают зависимых `Directionality`.
- **TP10, остались на старой форме:** четыре теста `text.rs` (рост фрагмента при масштабе
  текста, счёт зависимых от `Directionality`, курсор над ссылкой, действие фокуса
  вспомогательной технологии); шесть тестов `editable_text_handles.rs` (паника слушателя во
  время ввода, лупа: виды слоёв, тактильная отдача, выделение текста в дереве доступности);
  `editable_text_platform_selection.rs`, `editable_text_clipboard.rs` и 42 теста
  `editable_text.rs` (хост ввода и текстовое хранилище в `TestWindow`, события IME, буфер
  обмена и первичное выделение, ответ «клавиша поглощена» у `press_keys`, чтение внутренних
  размеров, предки картинки в дереве слоёв); остатки `selection_area_input.rs`,
  `selection_area_handles.rs`, `selection_area_menu.rs`, `selection_menu.rs`,
  `context_menu_area.rs` (буфер обмена, действия узла `ShowContextMenu` и `Click`, хуки сбоя,
  паника шага, преобразования слоёв, `SignalProbe`, таблица `flui_testing::gesture_alternatives`)
  и весь `selection_area.rs` (дерево AccessKit, текст узла, `SetTextSelection`, первичное
  выделение).
- **TP11, остались на старой форме:** `page_view.rs` (ответ менеджера фокуса, действия узла),
  `page_view_events.rs` (паника в обратном вызове, семантическое действие прокрутки),
  `sliver_persistent_header.rs` (замена `Vsync` окна), `animated_list.rs` (прозрачность строки
  как произведение, переопределение движения, паника при сбросе элемента), `lazy_list.rs`
  (бюджет проходов полосы, размер не размещённого элемента), `carousel.rs` (номер в наборе,
  порядок узлов, фокус вспомогательной технологии), `nested_scroll.rs` (прокрутка по направлению
  у узла по идентификатору, ответ менеджера фокуса, перехват паники по шагам, владелец
  платформенного перетаскивания), `refresh_indicator.rs` (действие узла по идентификатору,
  таблица соответствия), 18 тестов `scroll.rs` (диапазон прокрутки и флаг скрытого узла, замена
  `Vsync`, второе устройство ввода, колёсико в щелчках и страницах, пальцы на трекпаде без
  движения, граф сигналов), остальные файлы прокрутки и жестов.
- **TP12, остались на старой форме:** `first_click.rs` (отметка первого клика), `raw_button.rs`,
  `pointer_vocabulary.rs`, `drag_and_drop.rs` (вибрация, курсор, перетаскивание ОС, действия
  доступности узла); части `listener.rs`, `touchpad_pan.rs` (свайп тремя пальцами),
  `swipe_actions.rs`, `gesture_detector.rs` (`PanZoom`, события с заданным временем,
  `SignalProbe`, паника шага), `anchored_drag.rs` (`Increment` и `Decrement`, клавиши, тактильная
  отдача, проверка попадания), `collapsing_header.rs` (`ScrollUp` и `ScrollDown`, коэффициент
  пикселей окна).
- **TP13, остались на старой форме:** `navigator.rs`, `router.rs`, `hero*.rs`,
  `page_route.rs`, `transition_route.rs`, часть `implicit_animations.rs`, `transitions.rs` и
  `activity_indicator.rs` (строки, которые ведут контроллер на реестре, принадлежащем тесту).
- **TP14:** фокус, семантика и изображения (`focus.rs`, `semantics.rs`, `keyboard_focus/`,
  `collection_semantics.rs`, `image*.rs` и соседние файлы) целиком на старой форме.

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
  `composited_layer_update_readback.rs`, `ui_pass/owner_callbacks.rs`), бенчи
  `flui-widgets` и `flui-material`. `HeadlessHost` остаётся публичным: на нём стоят тесты
  контрактов ниже виджета (`flui-runtime`, `flui-native`, `flui-system`) и нескольких окон
  одной среды, а `Tester` со вторым окном повторял бы `AppRun`.
- **Проверка:** `rg -lw HeadlessHost crates/flui-widgets/tests packages` называет только файлы из
  записи ADR-0400 в `docs/gaps.md`; `app_run_waits_in_virtual_time`: ожидание в 5 с занимает
  меньше 100 мс настенного времени.

### TP18. Драйвер и CLI

- **Что:** `Driver` становится `Device: Connection`; `Window`,
  `Launch::headless`,
  `scenario.rs`, `steps.rs`, закрытый `trait Connection`, `in_process.rs` и фича `headless`
  удалены; методы только устройства (`perform_via`, `os_tree`, `release_input`, пиксельные
  предикаты) остаются у `Device`; кодек PNG уходит в фичу `codec` `flui-painting` рядом с фичей
  `decode` и её границей размера, метрика и хранилище эталонов в её фичу `pixels`, дорожки,
  трасса и снятие кадров драйвера зовут их, инварианты `pixels::Baselines` и `pixels::codec`
  переезжают из `crates/flui-driver/ARCHITECTURE.md` в `flui-painting`; команды `flui-cli`,
  которые зовут `Driver`, получают `Device`; нативным раннерам, ещё не
  собирающим половину хоста, заводится пункт в `docs/gaps.md` и строка в
  `crates/flui-native/platform-parity.toml`; `scenarios::gallery` и остальные сценарии драйвера
  переносятся в `scenarios!`, а первый пример получает цель `device`, которую ночные
  платформенные прогоны запускают через `each::<Device>`. Спека `flui-driver` правится тем же PR.
- **Проверка:** nextest драйвера, CLI и `flui-painting` с тестом живого агента;
  `rg 'Launch::headless' --glob '*.rs'` = 0;
  `cargo heli tree -p flui-driver -e normal` не называет `flui-testing`; compile-fail на `pump_for`
  у `Tester<Device>`; прогон цели `device` на Linux в CI-образе, ссылка в теле PR.

### TP19. Двойники

- **Что:** по одному PR на шов, каждый сначала проверяет импорты переносимого типа: буфер обмена
  и первичное выделение в `flui_interaction::testing`, хаптика, текстовый ввод, `TestSink`,
  двойники окна.
- **Проверка:** каждого удалённого имени 0; набор `flui-native` на Linux; PR называет ручные
  прогоны на Windows и macOS.

### TP20. Золотые снимки

- **Построено:** хранилище и метрика эталонов `crates/flui-painting/src/pixels/golden.rs`,
  цель `golden` `flui-engine` с `crates/flui-engine/tests/goldens/goldens.toml`.
- **Осталось:** шов `golden::Rasterize` (объявлен в `flui_layer::testing`, кит его
  реэкспортирует: ADR-0400 §6), который реализует фича `testing` `flui-engine`, а фича `golden`
  фасада соединяет их; `Settled::golden`; цель `golden` в `flui-material`, около 30 снимков,
  шаг в задании `test` рядом с readback на Vulkan; `flui test --goldens`; два снимка `.snap`
  `flui-objects` становятся текстовыми снимками того же держателя (шесть снимков сгенерированных
  файлов `flui-cli` остаются как есть).
- **Опыт:** E5, E10.
- **Проверка:** несовпадение пишет diff; упавший прогон ничего не переснимает; адаптер, который
  отличается от названного, даёт `CannotVerify`; compile-fail на `golden` вне
  `Settled<'_, Headless<_>>`; ссылка на полный прогон в теле PR.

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
