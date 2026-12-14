# Фокус и клавиатура в приложении приёмки — задачи (уровень 1)

- **Статус:** утверждена 2026-10-29; исполнение. Сделаны T1–T13 и T17; T14 в PR, T15 у владельца (#3458), T16 закрывает спеку.
- **Дата:** 2026-10-05, переписан 2026-10-29
- **Design:** [design.md](design.md) («Работы» 1–8); требования — [requirements.md](requirements.md)
- **База:** `main` @ `220e0ab3b`
- **Итог:** осталось T14 и T16 (≈ 1,5 дня); T15 ждёт машину владельца

## Правила исполнения

- Задача = worktree = PR прямо в `main`. Перед PR — «Checking a change» из AGENTS.md:
  `cargo fmt --all`, clippy и nextest изменённых крейтов через heli (и зависимых, если менялся
  публичный API).
- Тест пишется через публичный API и падает с откатом production-правки (вывод в PR). Случаи,
  отличающиеся только вводом, — строки существующей таблицы.
- ID требований и задач — только в этом файле: не в именах тестов и не в коммитах.
- Каждый PR с видимым потребителю изменением добавляет `changelog.d/<branch-slug>.md`.
- **Где:** L — Linux CI; W — Windows на машине владельца; G — GPU readback.
- ID прежнего плана сохранены: на них ссылается `flui-interaction/completeness` (T4, T11 → T33;
  T15 → T47).

## Граф зависимостей

```mermaid
graph LR
  T2 --> T4 --> T11
  T11 & T12 & T9 --> T13
  T12 --> T14
  T2 --> T16
  TI5["text-ime T5"] & SF9["send-flip T9"] --> T9
  T13 & FD11["flui-driver FD11"] --> T15
  T14 & T15 --> T16
  T4 & T11 --> C33["completeness T33"]
```

## Сделано

| ID | Что | Где на `main` |
|---|---|---|
| T1 | Контракт: типы и сигнатуры | вошёл в T3 и T8 (интеграционная ветка `interaction/completeness`, #1733) |
| T3 | Ядро `flui-interaction`: `Stale`, `NotificationInFlight`, `FocusCause`, модальность, журнал нажатий, единица обхода, маркер осиротевшего primary | `nested_replacement_publishes_no_stale_edge`, `key_repeats_follow_their_key_down`, `input_method_keys_never_reach_the_walk` |
| T5 | Win32: `WM_XBUTTON*` — pointer X1, ответ `TRUE` | `crates/flui-native/src/input/windows/mod.rs` |
| T6, T7 | Рантайм: `note_pointer_input`, X1 → `BrowserBack`, `forget_pressed_keys`, `settle_orphaned_focus` в кадре | `focus_survives_rebuild_and_moves_on_removal` |
| T8 | `flui-widgets/interaction`: `on_release`, интенты, `DefaultFocusTraversal`, `FocusRing`, `RawButton`, `Focus` `Assistive`; no-op интенты в `EditableText` | `keyboard_activation_matches_click`, `raw_button_activates_from_the_keyboard`, `stale_focus_request_is_inert`, `focus_indicator_follows_input_modality`, `keyboard_continues_after_callback_panic`, `keys_typed_in_a_field_stay_in_the_field` |
| T10 | Маршруты: фокусируем только текущий, предварительный push, окончательный pop, Back/Dismiss | `first_tab_enters_the_current_route`, `push_moves_focus_into_the_new_route`, `pop_restores_the_opening_element`, `keys_during_transition_reach_only_the_top_route`, `back_keys_pop_only_the_current_page` |
| T2 | ADR «Pinned lazy children and the focusable list» | ADR-0265 (Accepted), `Superseded-by` в ADR-0056 |
| T4 | Аренда `KeepAliveLease::pin`, закреплённый слот в ленивых слайверах | `harness_lazy_slivers_keep_a_pinned_child_out_of_band`, `a_pinned_row_stays_announced_until_its_pin_is_released` |
| T9 | `autofocus` у `EditableText`, `TextField`, `RawTextFormField` и Material `TextField`/`TextFormField`; Alt+Left/Right вне Apple не поглощается | `an_autofocus_field_takes_the_focus_on_mount`, `back_keys_pop_only_the_current_page`, `push_moves_focus_into_the_new_route` |
| T11 | `ListView::focusable`, `semantics_label`, `empty_label`; `ListItemFocus`; первый production-вызов `register_traversal_entry` | `list_keyboard_navigation`, `focused_row_is_pinned_while_scrolled_away` |
| T12 | `ThemeData::focus_ring`, `Theme` ставит `DefaultFocusRingStyle`, `InkWell` рисует кольцо | `theme_installs_the_focus_ring_style` |
| T13 | Приложение приёмки: модуль `keyboard` | `tab_order_covers_every_screen`, `the_notes_list_moves_by_row_page_and_end`, `a_note_route_takes_the_focus_and_gives_it_back`, `held_enter_activates_once`, `window_reactivation_restores_focus`, `retry_from_the_keyboard_hands_the_focus_on` |
| T17 | `FocusableSliver`, `GridView::focusable` | `sliver_keyboard_navigation`, `grid_keyboard_navigation` |

## Осталось

| ID | Задача | Где | Готово, когда | Статус |
|---|---|---|---|---|
| T14 | GPU readback `focus_indicator_is_painted`: внешняя и внутренняя полоса и середина контрола без кольца, с кольцом и после blur; контраст полос по WCAG 2.4.13 не ниже 3:1 | G (CI `test (gpu)`, Vulkan) | строки встроенного кольца на светлом, тёмном и сером контроле и кольца темы зелёные; без `set_focus_ring` или с кольцом поверх середины тест падает | в PR |
| T15 | Нативный сценарий flui-driver на приложении приёмки (Windows) | W | датированный прогон на SHA | к прогонам владельца (#3458) |
| T16 | Закрытие: `crates/flui-widgets/ARCHITECTURE.md` (фокус списка, закрепление, кольцо), удаление спеки | L | у каждого R тест из таблицы ниже, кроме R18 (T15) | после T14 |

## Требование → тест

| R | Тест или прогон | Задача | Статус |
|---|---|---|---|
| R1 | `first_tab_enters_the_current_route`; строка приёмки | T10; T13 | сделано |
| R2 | `tab_order_covers_every_screen` | T13 | сделано |
| R3 | `keyboard_activation_matches_click`, `raw_button_activates_from_the_keyboard` | T8 | сделано |
| R4 | `focus_indicator_is_painted` | T14 | в PR (T14) |
| R5 | `list_keyboard_navigation`; строка приёмки | T11; T13 | сделано (приёмка `the_notes_list_moves_by_row_page_and_end`) |
| R6 | `focused_row_is_pinned_while_scrolled_away`; строки harness закреплённого ребёнка | T11; T4 | сделано |
| R7 | `push_moves_focus_into_the_new_route` (+ строка поля с `autofocus`); строка приёмки | T10, T9; T13 | сделано (приёмка `a_note_route_takes_the_focus_and_gives_it_back`) |
| R8 | `pop_restores_the_opening_element`, `late_autofocus_does_not_override_the_restored_focus` (+ строки списка); строка приёмки | T10, T11; T13 | сделано |
| R9 | `back_keys_pop_only_the_current_page` (+ «Alt+Left из поля»), `keys_typed_in_a_field_stay_in_the_field`, `input_method_keys_never_reach_the_walk` | T10, T8, T3; T9 | сделано |
| R10 | `window_reactivation_restores_focus`; шаг Alt+Tab | T13; T15 | сделано; шаг Alt+Tab — T15 |
| R11 | `keys_during_transition_reach_only_the_top_route` | T10 | сделано |
| R12 | `key_repeats_follow_their_key_down`; `held_enter_activates_once`; удержание Enter | T3; T13; T15 | сделано; удержание на устройстве — T15 |
| R13a | `reentrant_request_during_notification_is_applied_after_and_published_in_order` | T3 | сделано |
| R13b | проверка `focused` после каждого шага R2 и R5 | T13; T11 | сделано: `AppRun::focused` сверяет узел `focused` с primary focus на каждом чтении |
| R13c | `nested_replacement_publishes_no_stale_edge` | T3 | сделано |
| R14 | `stale_focus_request_is_inert` | T3, T8 | сделано |
| R15 | `focus_survives_rebuild_and_moves_on_removal`; строка приёмки «Retry» | T7; T13 | сделано (приёмка `retry_from_the_keyboard_hands_the_focus_on`) |
| R16 | `keyboard_continues_after_callback_panic` | T8 | сделано |
| R17 | `focus_indicator_follows_input_modality` (+ строки Material) | T8; T12 | сделано (`theme_installs_the_focus_ring_style` для Material) |
| R18 | нативный сценарий flui-driver | T15 | — |

## Владельцы общих файлов

| Файл | Правило |
|---|---|
| `crates/flui-widgets/src/text/editable_text.rs` | порядок: text-ime T5 (#1958) → send-flip T9 → **T9** |
| `crates/flui-view/src/owner/keep_alive.rs`, `sparse_children.rs` | **T4**; completeness T33 (`ReorderableList`) после T4 и T11 |
| `crates/flui-widgets/tests/keyboard_focus/` | каждая задача правит свой файл; `mod list;` вносит T11 |
| `tests/fixtures/acceptance_app/` | **T13** добавляет модуль `keyboard`; `smoke.rs` и `testing.rs` не переписывает, а дополняет помощниками клавиш |
| `crates/flui-sdk/tests/surface.rs` | T11 и T12 добавляют свои строки |
