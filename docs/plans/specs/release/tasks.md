# Первый релиз FLUI на crates.io — статус

- **Статус:** черновик вместе с [requirements.md](requirements.md). Даты нет: релиз ждёт ворот
  готовности. Из пяти ворот пройдены двое, рендер и цена контрола; снимок API и имена
  крейтов в работе, тестовый API авторов не начат.
- **Сверено с:** `main` @ `f3e5197` (2026-11-13): спеки фич, [`docs/gaps.md`](../../../gaps.md),
  статусы ADR, открытые issue `priority: critical` и `priority: high`. Сверка чтением кода, не
  запуском.

Статусы: `не начато` → `в работе` → `ждёт прогона` (код и headless-тесты на main, остался
нативный прогон) → `готово`. Работа без своей спеки ведётся тредом проекта, который назван в
столбце «Кто ведёт»; спека фичи ведёт свои задачи сама, здесь только её итог.

## Ворота готовности

| Ворота | Состояние на main | Статус |
|---|---|---|
| Рендер | спека render-scaling закрыта; остаток в `docs/gaps.md` (пункты ADR-0304 и ADR-0305) и в `crates/flui-native/platform-parity.toml` | закрыта |
| Цена контрола | `RawButton` и `InkWell` на узле ADR-0322; `RawButton` поверх `Text` добавляет 2 элемента, 1 узел рендера, 28 аллокаций и 3623 байта (`perf_raw_button_over_text`, базовая линия в `crates/flui-widgets/perf/baseline/raw_button_over_text.toml`). Все интерактивные контролы Material и Cupertino на узле; контрол, чьи провайдеры вложены меньше чем на четыре уровня, не копирует таблицу наследуемой области, сколько бы провайдеров ни стояло над ним (`a_provider_any_number_of_providers_up_is_found_and_the_nearest_shadows_it`, правило в `crates/flui-view/ARCHITECTURE.md`); слот слаба рендера `RenderNode` — 216 байт в отладочной сборке, 208 в выпускной (`render_node_slot_stays_within_its_budget`); байты держит базовая линия, которая только падает (ADR-0322, «Decision drivers»); цель 3 КБ снята владельцем | сделано |
| Снимок публичного API (R3) | до первого релиза снимка нет: ADR-0375 снял `cargo xtask public-api` и `api-closure`, поверхность фасада читается в диффе кода; фасад ещё реэкспортирует внутренние крейты целиком | контракт API возвращается отдельным ADR перед публикацией |
| Тестовый API авторов (R19) | `src/testing.rs` отдаёт `Tester`, `find` и `rendering`; драйверов фреймворка три: `widgets::lay_out`, `widgets::harness::mount` и `HeadlessHost`, все кадры которых — `UiRuntime::pump`. Тест шаблона `flui create` (`crates/flui-cli/src/templates/counter.rs`) идёт через `Tester`. | в работе |
| Имена крейтов (R21) | на crates.io занято одно имя, `flui-cli` (`0.1.0`, поэтому в поезде `0.1` пакет `flui-cli` выходит как `0.1.1`, остальные пакеты поезда, `flui-sdk` и `flui-driver` как `0.1.0`, D7); публикуемые манифесты: `rg -l '^publish = \["crates-io"\]' --glob '**/Cargo.toml'`. Заглушки публикуются с машины владельца после того, как он подтвердит список | в работе |

## Требования

| Требование | Состояние на main | Что осталось | Кто ведёт | Статус |
|---|---|---|---|---|
| R1 consumer по реестру | `acceptance_app_runs_through_the_facade` и `external_consumers_extend_and_test_through_the_facade` (`tests/facade_consumer.rs`) собирают внешний проект по path | staging-реестр из `.crate`-файлов и consumer по нему | конвейер публикации, после R2 | не начато |
| R2 публикация | `flui-native` собирается на опубликованных `accesskit_windows` 0.35.3, `accesskit_ios` 0.3.0, `accesskit_android` 0.10.0, `third_party/` нет; чего в них нет, отвечает отказом: курсор скринридера на iOS и Android `AssistiveFocusSupport::Unreported` (`each_native_adapter_says_whether_it_reports_the_assistive_cursor`), нет `ScrollPattern` на Windows и `viewIdResourceName` на Android ([gaps](../../../gaps.md#accessibility-bridge-fidelity-properties-and-announcements)); `cargo package` не проверяется | запросы в AccessKit (подаёт владелец, срок 2026-12-01); проверка `cargo package` всех публикуемых крейтов в порядке зависимостей | тред «Подготовить публикацию `flui-native` без форков» | в работе |
| R3 снимок API | см. ворота; `pub unsafe` конструкторы ID удалены (#2507) | корни крейтов реэкспортируют выбранные имена; контракт API перед публикацией (ADR-0375) | тред «Снять снимок публичного API» | в работе |
| R4 граф по умолчанию | `ordinary_facade_graph_excludes_test_support` есть; HTTP — фича фасада `http`, выключенная по умолчанию, у `flui-app` `default = []` (#2465); в `Cargo.lock` две версии `zbus` (5.19 и 6.1) | HTTP и TLS в запрещённом списке теста; одна версия `zbus` | тред «Убрать лишнее из графа и фич» | в работе |
| R5, R6 persistence | спека [persistence](https://github.com/vanyastaff/flui/blob/ac1a6179b47a8918d42bff25382ba56f129c9532/docs/plans/specs/persistence/tasks.md) закрыта: код и headless-строки на `main` | нативный прогон через `flui-driver` FD11 ([gaps](../../../gaps.md#most-implemented-rows-never-ran-on-their-environment)) | тред драйвера, владелец (устройство) | ждёт прогона |
| R7 IME | спека [text-ime](https://github.com/vanyastaff/flui/blob/ac1a6179b47a8918d42bff25382ba56f129c9532/docs/plans/specs/text-ime/tasks.md) закрыта: код и строки IME приложения приёмки на `main` | нативный прогон IME на Windows через FD11 ([gaps](../../../gaps.md#most-implemented-rows-never-ran-on-their-environment)) | тред драйвера, владелец (устройство) | ждёт прогона |
| R8 клавиатура | спека `focus-keyboard` закрыта: код и тесты на `main` (`crates/flui-widgets/ARCHITECTURE.md`, «Focus, actions and keyboard») | нативный тур flui-driver на Windows: строка `keyboard-focus-tour` в `crates/flui-native/platform-parity.toml` | тред драйвера, владелец (устройство) | ждёт прогона |
| R9 readback | readback есть только у композитного слоя (`tests/composited_layer_update_readback.rs`); экраны приложения приёмки не сверяются | readback экранов приёмки через путь окна; после закрытия пунктов ADR-0304 и ADR-0305 в `docs/gaps.md` | после закрытия пунктов рендера | не начато |
| R10, R11 teardown и паники | спека [teardown](https://github.com/vanyastaff/flui/blob/ac1a6179b47a8918d42bff25382ba56f129c9532/docs/plans/specs/teardown/tasks.md) закрыта: код и headless-строки на `main` | нативный прогон строк выхода через лейн `os` драйвера (FD11; [gaps](../../../gaps.md#most-implemented-rows-never-ran-on-their-environment)) | тред драйвера, владелец (устройство) | ждёт прогона |
| R12 скринридер | дерево доступности публикуется без фичи на трёх десктопах; датированного прогона Narrator нет | прогон Narrator на Windows | владелец (устройство), сценарий драйвера | ждёт прогона |
| R13 бюджеты | задание `test` держит аллокации, байты и узлы; бюджетов времени кадра, памяти и старта на эталонной машине нет | замер и публикация бюджетов, профиль фаз кадра | тред perf-гейтов, после ворот рендера | не начато |
| R14 платформы | Windows: нативные строки идут через `flui-driver` (лейн Windows FD11 построен, `crates/flui-driver/tests/windows_lane.rs`; нативного прогона приёмки нет); Linux: нативный хост, CI; статусы: [`platform-parity.md`](../../../platform-parity.md) | нативный прогон приёмки на Windows на SHA релиза | тред драйвера, владелец (устройство) | не начато |
| R15 CI | #2454 и #2455 (красные CI и ночные прогоны) закрыты | зелёные 7 дней до тега; версия `0.1.0` во всех манифестах поезда (`0.1.1` для `flui-cli`, D7); `CHANGELOG.md` из `changelog.d/` | координатор перед тегом | не начато |
| R16 issue | таблица ниже: #1043, #551, #1092, #1040 закрыты с тестами, зонтик #566 закрыт; 14 открыты и стоят у ворот и требований | release notes для оставшихся | координатор | в работе |
| R17 книга | 2085 строк в `book/src`; учебник из девяти глав (`book/src/tutorial/`) собирает своё приложение заметок, его код целиком в `examples/notes.rs`; каждая глава книги это doctest фасада (`src/book.rs`: `every_chapter_of_the_book_is_doctested`, `no_rust_sample_in_the_book_is_ignored`), задание `samples` в `docs.yml` собирает их на PR, `doc-test` на main; фрагментов `rust,ignore` нет | прогон учебника на опубликованной версии после публикации (R2); сборка rustdoc на docs.rs; сверка README с матрицей платформ, MSRV и лицензией | тред «Сделать книгу компилируемой и написать учебник» (закрыт), координатор перед тегом | в работе |
| R18 форма виджета | конструктор с setter'ами, дети как `ViewSeq` (`Column::new((a, b))`); обязательный ребёнок в `new`, необязательный через `.child(…)` (#2484, #2506); колбэки с именами Flutter (`on_pressed`); контекст везде `ctx`, методы описаний без `with_` (ADR-0325; гейты xtask сняты ADR-0371, правило читают ревьюеры) | нет | тред «Привести имена и форму child к одному правилу» | готово |
| R19 тестовый API | см. ворота | один вход `flui::testing` на локаторах драйвера; лишние драйверы из фасада; шаблон `flui create`; диагностика переполнения Flex (`crates/flui-objects/src/layout/flex.rs`) после ворот рендера | тред «Дать авторам один тестовый API» | не начато |
| R20 агент | `flui run --agent`, `flui mcp` (окна, дерево, поиск по локатору, действие, ожидание условия, часы анимации), `flui record` (`crates/flui-cli/src/commands/`); ночные прогоны на десктопах: `an_agent_drives_the_acceptance_app_on_the_desktop` (приложение приёмки: главная → Settings → назад, каждая страница через инструмент ожидания, сегодня `flui_wait`, по ADR-0403 §7 — `wait_until`) и `an_agent_presses_the_counter_on_a_live_device` (`crates/flui-cli/tests/cli_live_agent.rs`) | зелёный ночной прогон обоих сценариев на Windows, Linux и macOS (иначе macOS «без прогона»); после выпуска — инструменты `inspect_widget_tree`, `inspect_render_tree` и `inspect_layer_tree`: ярус Inspect модель видит только через `--caps`, а выбора ярусов у `flui mcp` нет, так что они приходят вместе с ним | тред драйвера | в работе |
| R21 имена | см. ворота | подтверждение списка владельцем; публикация заглушек | тред «Занять имена крейтов на crates.io» | в работе |
| R22 пустые фичи | пустые фичи удалены (#2465) | — | тред «Убрать лишнее из графа и фич» | готово |
| R23 профиль шаблонов | шаблоны `flui create` кладут `[profile.dev.package."*"]` и release-профиль (`crates/flui-cli/src/templates/mod.rs`, #2465, #2498) | базовая линия холодной сборки | тред «Убрать лишнее из графа и фич» | в работе |
| R24 один вход | окна сверх первого открываются через `Windows` (ADR-0446); входы `run_app`, `run_app_android`, `AppLaunch` (`src/lib.rs`) ещё живы, один `run_app` и `#[flui::main]` в открытом #2483 | слить #2483 | тред «Свести запуск к одному `run_app`» | в работе |
| R25 навигация | пункт ADR-0093 в `docs/gaps.md`: Router, `push_for_result`, `WidgetsApp::router` есть; именованные маршруты и двери `NavigatorHandle` живы, роутера в `MaterialApp` и `CupertinoApp` нет | достроить ADR-0093 | тред «Оставить одну форму навигации» | в работе |
| R26 закрытые enum | `#[non_exhaustive]` на части публичных `enum`; линта нет | правило и clippy-линт | тред снимка API | не начато |
| R27 состояние виджета | состояния каталогов рождаются со своими хэндлами в `create_state`; `StateCell` рядом с `Signal` (решение 7 аудита) | решить судьбу `StateCell` | тред инвентаря | в работе |

## Открытые issue critical и high

Сверка с main 2026-11-12. Issue закрыт, когда тест на main доказывает то, что он просит, и
прогон этого теста записан в комментарии к issue. Остальные стоят у ворот или требования, к
которым относятся, с тем, кто их ведёт.

### Закрыты с доказательством

| Issue | О чём | Тест на main |
|---|---|---|
| #1043 (critical) | время жизни нативного окна в `Renderer` | `renderer_new_rejects_borrowed_window` и `surface_factory_rejects_borrowed_window` (`crates/flui-engine/tests/compile_fail/`): заимствованное окно не проходит `Renderer::new`, цель держит `Arc<dyn WindowTarget>` |
| #551 (critical) | `OwnerPlatform` и власть цикла событий | `owner_platform_is_not_send` (`crates/flui-native/tests/ui/`), `proxy_open_window_contract` (`crates/flui-native/tests/proxy_open_window.rs`): владелец не покидает поток, очередь окон ограничена и возвращает запрос |
| #1040 | устаревшие уведомления фокуса при повторном входе | `node_listener_reentry_publishes_each_transition_in_order` (репродьюсер issue, A → B → C и A → B → C → B) и `bounded_focus_reentry_publishes_in_order_and_recovers` (`crates/flui-interaction/tests/focus_retention.rs`) |
| #1092 | раскладка физических клавиш winit | winit удалён; клавиши нативных хостов: `an_evdev_code_names_its_physical_key` (`crates/flui-native/src/input/linux/xkb.rs`), `physical_keys_agree_across_backends` (`crates/flui-native/tests/backend_conformance.rs`); доставку до виджета ведёт #1123 |
| #566 (critical) | трекер Runtime.1 | зонтик над #551, #558–#565; закрыт со ссылкой на эту спецификацию, остаток — в таблице ниже |

### Открыты

| Issue | О чём | Состояние на main | Ворота или требование | Кто ведёт |
|---|---|---|---|---|
| #1037 | частичный damage по идентичности слоя | на нативных хостах есть (ADR-0304); веб рисует кадр целиком (`DirectSink`) | пункт ADR-0304 в `docs/gaps.md` | закрытая спека render-scaling |
| #559 | поток растра и политика задержки | ADR-0045 заменён ADR-0305; остаток — пункт ADR-0305 в `docs/gaps.md` | ворота «Рендер» | тред «Один GpuContext» |
| #565 | выпуск проверенного публичного API | нет одного теста: это ревью поверхности | ворота «Снимок публичного API» (R3) | тред «Снять снимок публичного API» |
| #563 (critical) | инфраструктура соответствия native и headless | `HeadlessHost`, записи и повтор в `flui-testing`; прогоны — запись [Most implemented rows never ran on their environment](../../../gaps.md#most-implemented-rows-never-ran-on-their-environment) | R14 | тред драйвера (FD11), ночные прогоны |
| #542 | именованные маршруты, PopScope с результатом | ADR-0093 убирает именованные маршруты; `push_for_result` и `pop_with` есть, `PageHandle` и `maybe_pop` нет | R25 | тред «Оставить одну форму навигации»; закрыть с указателем на ADR-0093, когда R25 готово |
| #558 | жизненные циклы Task, Worker, Service | ADR-0049; сервисы, протокол закрытия и `Persisted` есть; `ProcessWorker` отложен; одного теста на весь issue нет | R10, R11 | спека `teardown`; переписать issue под остаток |
| #1039 | локальные линейные коммиты топологии рендера | квадратичное удаление и глобальный `needs_render_reorder` ушли: `DirtyRenderOrder` обходит только грязные фронтиры рендер-родителей (`crates/flui-view/src/tree/element_tree/render_children.rs`) | R13 | тред perf-гейтов |
| #1041 | обход всей арены при заимствовании грязных поддеревьев | `collect_disjoint_mut` обходит slab на каждый корень (`crates/flui-rendering/src/storage/tree.rs`) | R13 | тред perf-гейтов |
| #540 | выделение, многострочность, скрытый ввод в `EditableText` | выделение, скрытие и ручки есть; многострочного поля нет ни на одном хосте ([No text input on mobile and the Web](../../../gaps.md#no-text-input-on-mobile-and-the-web)): недостающая возможность, не дефект | известное ограничение первого выпуска в release notes; поле — после ворот «Рендер» | тред инвентаря |
| #546 (critical) | корпус верности виджетов Flutter (issue сверяет с 3.44; с 3.50 виджеты Material и Cupertino — пакеты `material_ui` и `cupertino_ui` из `flutter/packages`, корпус берёт их оттуда) | чек-лист вехи над #540, #542 | release notes | координатор |
| #1091 | изменения геометрии текста без полного relayout | канала нет | после релиза, новый API | тред perf-гейтов (текстовая полоса) |
| #560 | рантайм под управлением хоста, interop с wgpu | нет; запись [Add-to-app](../../../gaps.md#add-to-app-no-flui-view-inside-an-existing-native-app) | вне scope | — |
| #562 | ворота последовательного и параллельного исполнения | отложено до параллельной раскладки (D5) | вне scope | — |
| #564 | эталонное многооконное приложение | нет | вне scope | — |

## Требование → доказательство

| Требование | Тест или прогон | Статус |
|---|---|---|
| R4 | `ordinary_facade_graph_excludes_test_support` | есть; HTTP и TLS ещё не в запрещённом списке |
| R5, R6 | строки persistence на приложении приёмки (`tests/fixtures/acceptance_app/persistence.rs`) | есть headless |
| R10, R11 | строки teardown на приложении приёмки (`tests/fixtures/acceptance_app/teardown.rs`) | есть headless |
| R20 | `an_agent_drives_the_acceptance_app_on_the_desktop`, `an_agent_presses_the_counter_on_a_live_device` (ночные, `FLUI_CLI_LIVE_DEVICE=desktop`), `an_agent_reads_and_taps_the_app_run_with_agent_through_mcp` (PR CI, тестовое приложение), `a_locate_searches_the_window_its_call_or_its_locator_names` и `a_wait_lets_the_app_hold_its_answer_for_the_timeout_it_names` (`crates/flui-cli/src/agent/mcp.rs`) | есть; ждёт зелёного ночного прогона |
| остальные | из `tasks.md` спек фич и PR тредов | — |

## Карточки (мелкие правки без спеки)

| Карточка | Доказательство | Статус |
|---|---|---|
| Док `flui-widgets` описывает `bon`-builder'ы, которых нет | `crates/flui-widgets/src/lib.rs` (описывает конструктор с setter'ами, R18) | готово |
| Rebuild любого UI-рантайма будит только последнее открытое окно (выведено чтением 2026-10-05, не перепроверено) | `runtime_frame_wake_reaches_its_window_after_sibling_installation` и `loop_frame_wake_reaches_all_open_windows_and_survives_closing_a_sibling` (`crates/flui-app/src/app/runner/host_delivery_tests.rs`) | готово |

Номера ADR-0128–ADR-0134 и ADR-0137–ADR-0141, которые прежняя редакция этой спеки
резервировала, не заняты и не переиспользуются.
