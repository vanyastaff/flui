# layer-verification: задачи

- **Статус:** утверждена 2026-11-30 (решение координатора по поручению владельца). Состояние
  каждой задачи в таблице «Задачи».
- **Дизайн:** [design.md](design.md); требования: [requirements.md](requirements.md); решение:
  [ADR-0406](../../../adr/ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
- **База:** `main` @ `0afed8f`. Имена сняты поиском; перед правкой сверить.

## Правила исполнения

- Задача это один PR или два; `main` после каждого собирается и проходит CI.
- Изменение в крейтах конвейера это фича `testing` или тесты крейта. Решение координатора
  (2026-11-30): это не изменение конвейера, пока release-сборка и сборка без `testing` не
  меняются ни на байт и perf-гейты зелёные; тело PR называет это решение. Два изменения вне
  этой рамки названы в своих задачах: исправление `PipelineOwner::reassemble` (LV2, дефект) и
  перенос damage текстур в `RasterBase` (LV5, разрешён координатором на условиях, записанных там).
- Опыт снимается в задаче, которая его ставит; его число записывается в
  [design.md](design.md), а число, меняющее решение, в ADR-0406.
- `crates/flui-testing/src/frame.rs`, `scenario/tester.rs` и модуль `golden` правит и тред
  платформы тестирования; перед задачей сверить с ним, кто сейчас пишет эти файлы.

## Задачи

| Задача | Состояние | Зависит от |
|---|---|---|
| LV1. Слепок кадра | часть 1 сделана: слепок в памяти и сравнение; из части 2 сделаны шов `Semantics`, файлы слепка, заголовок, писатель тестера и `FLUI_TEST_CAPTURE_EVERY`; не сделана строка `Scene` таблицы подложенных изменений (ждёт LV5); X1 снят | `Frame` из TP4 (на `main`) |
| LV2. `recompute` | исправление `reassemble` сделано (кэш layout и layout-poison); глагол сделан со строками `Build`, `Configuration`, `Layout`, `Paint` и `Semantics` и пишет оба слепка, когда разошёлся; строка `Scene` не сделана | LV1 |
| LV3. Пересчёт в конце теста | не начата; опыты X2, X3 сняты (design.md), ждут закрытия найденных дефектов и ADR | LV2; опыты X2, X3 |
| LV4. Перекрёстные проверки | не начата; опыт X4 снят: проверка 1 входит с LV3, проверка 2 не принята | LV1; опыт X4 |
| LV5. Движок под тестом: `Raster` и `Pixels` | не начата | TP20; LV2; перенос в `RasterBase` не ждёт ничего |
| LV6. Золотой набор примитивов движка | не начата | TP20 |
| LV7. Контракт предсказаний бокса в ките | сделана: функция кита, её `Coverage` и строки каталога; бокс без сухого layout пока не может об этом сказать (`NO_DRY_LAYOUT` в `crates/flui-objects/tests/harness/predictions.rs`) | нет |
| LV8. Корпус чисел Flutter | частично: 77 случаев, генератор и чтение; сравнение ждёт `layout.json` (X5: SDK Flutter в контейнере треда не запускается, файл порождается на машине владельца) | `every_corpus_case_builds_its_boxes`; `every_corpus_case_lays_out_as_flutter_does` под `#[ignore]` до файла |
| LV9. Счётчики растра в отчёте и группировка сдвинувшихся ключей | группировка сделана (`a_hold_names_the_section_of_each_moved_key`, файлы базы не тронуты); раздел `raster` не начат | LV5 для раздела `raster` |
| LV10. `flui test --capture` и документы | частично: флаг, корень по коммиту, раздел «Поиск слоя», строка «Current forms», ADR-0406 §2 под фильтр; снятие пункта `docs/gaps.md` и `Implemented` ждут остальных задач | LV1, LV2 |
| LV11. Цель `perf` движка | не начата | LV5; опыт X6 |

Разделы и подтверждения сделанных частей лежат в этом файле на коммите [`0afed8f`](https://github.com/vanyastaff/flui/blob/0afed8f2c168909e9a0a9becab176b2778480a87/docs/plans/specs/layer-verification/tasks.md).

### LV1. Слепок кадра

- **Что:** `Seam` с `reads`, `FrameCapture`, `CaptureHeader` (с шагом, номером кадра и списком
  швов), `Divergences` в `flui_testing::frame`; `Frame::capture`; записи `Build`
  (`flui_view::testing`), `Configuration` и `Layout` (печать `render_snapshot`, ограничения
  рядом с размером), `Paint` (чтение содержимого границ в `flui_rendering::testing`),
  `Semantics`, `Scene`; `write`, который заменяет прежний слепок и отказывает каталогу с чужим,
  и `try_read`, который читает по списку заголовка, вне `wasm32`; путь `<корень>/<пакет>/<бинарник>/<тест>/<тестер>/<шаг>/`; отказавший
  шаг пишет слепок через хук соединения, разошедшийся `recompute` пишет два снятых слепка, и
  типизированный исход печатает диагноз; слепок каждого вернувшегося шага по `FLUI_TEST_CAPTURE_EVERY`.
  Конец тестера не пишет ничего.
- **Опыт:** X1.
- **Проверка:** `captures_of_two_mounts_of_one_view_are_equal`,
  `a_frame_reached_by_patches_and_the_frame_painted_whole_capture_alike`,
  `a_capture_survives_its_text`, `a_planted_change_moves_its_seam_and_its_readers` (строка на
  шов: сдвинулись шов и только его читатели, и каждое ребро `reads` показано строкой),
  `two_tests_and_two_testers_write_apart`, `a_second_run_leaves_nothing_of_the_first`,
  `a_directory_with_an_unlisted_seam_is_refused`, `every_raising_verb_leaves_a_capture`
  (строка на паникующий глагол, `checks` среди них), `a_connection_without_a_frame_says_so`,
  `measure_counts_no_capture`; compile-fail `capture` на `Tester` над обобщённым `Connection`;
  ожидаемая ошибка `try_`-формы файлов не оставляет.

**Осталось (часть 2).** Строка `Scene` таблицы
подложенных изменений (нужен приёмник, который подкладывает сцену: приходит с LV5).
Проверки части 2: `a_capture_survives_its_text` и все тесты записи на диск из списка выше.

**Сбой описания.** Сбой фактов дерева записывается фактом, сбой `Inspect::inspect` полем
`inspect_failed`; запись печатает текст паники только там, где её `Names` для упавшей части
хранят `inspect_failed`, а в остальных записях одно имя `inspect_failed`. Имя занято: поле,
которое описание пишет под ним, не записывается. Проверки:
`a_description_that_panics_keeps_its_line`,
`a_tree_that_panics_over_a_node_prints_its_message_with_the_facts`,
`a_node_whose_facts_and_description_both_panic_records_each_with_its_part`,
`a_panic_describing_a_layout_is_not_blamed_on_the_configuration`,
`a_field_written_under_the_failure_s_name_is_not_recorded`.

**Данные родителя.** То, что вид пишет в данные родителя ребёнка (доля flex, позиция в stack,
выравнивание ячейки), входит в запись `Configuration` строкой ребёнка полями с префиксом
`parent.` (`ParentData::inspect`); `offset` остаётся фактом `Layout`. Стенд ставит
`ParentDataSeed` на узел при монтировании через `PipelineOwner::update_parent_data`, как вид.
Проверки: `a_parent_data_view_s_setting_is_in_the_configuration_record`,
`parent_data_describes_what_a_view_set_under_parent_names`, строка «a box a parent-data view gives
more of its row» в `a_planted_change_moves_its_seam_and_its_readers`.

### LV2. `recompute`

- **Что:** исправление `reassemble` и глагол `Tester::recompute` со строками `Build`,
  `Configuration`, `Layout`, `Paint` и `Semantics` на `main`. Осталось: строка `Scene` (с LV5)
  и тест удержанной фоновой работы.
- **Проверка:** `a_planted_stale_result_is_named_at_its_seam`, строка на дефект таблицы
  ADR-0406 §3 без `Pixels`: вид с нечистым `build`; элемент с пропущенной зависимостью;
  render-объект, сменивший размер без метки layout; render-объект, чей запомненный intrinsic
  пережил свой вход; сменивший цвет без метки paint; сменивший подпись без метки семантики;
  узел сцены, оставленный патчем. Подложенные объекты живут в китах своих слоёв.
  `recompute_of_a_hidden_window_is_refused`; compile-fail `recompute` на обобщённом
  `Connection`; тест, что удержанная тестом фоновая работа остаётся удержанной; строка
  `recompute` в `every_raising_verb_leaves_a_capture`.

### LV3. Пересчёт в конце теста

- **Что:** зонд X2 и X3 по трём наборам. Если W4 и W5 выполнены: новая запись, которая меняет
  порядок проверок конца ADR-0400 §7 (место `recompute` до его `settle`, форма отказа от него с
  причиной, ответ `cannot_verify` у `Device` и `AppRun`), и её реализация. Если нет: числа в
  design.md и ADR-0406, `recompute` остаётся глаголом, и задача предлагает координатору прогон
  наборов в режиме пересчёта по расписанию на `main`, чтобы глагол не остался без вызовов.
- **Проверка:** числа X2 и X3 в design.md; дефекты, найденные зондом, починены своими PR.

### LV4. Перекрёстные проверки

- **Что:** две проверки из design.md зондом по наборам; вошедшие без ложных отказов
  добавляются той же записью, что и LV3.
- **Опыт:** X4.
- **Проверка:** на проверку тест с подложенным расхождением; число ложных отказов в design.md.

### LV5. Движок под тестом: `Raster` и `Pixels`

- **Что:** по шагам, каждый своим PR. (1) Damage пользователей обновлённых текстур кадра
  переезжает из `RasterHost` (`flui-app`) в `RasterBase` (`flui-layer`) без изменения
  поведения; разрешён координатором при условиях: отдельный небольшой PR, тест равенства damage до и после, perf-гейты и нулевые аллокации простоя зелёные, размер release без роста. (2) В `flui_layer::testing`: метод `Rasterize::record`,
  трейт `Present`, `RasterImage`, `RasterCounts`; кит их реэкспортирует. (3) Фича `testing`
  движка реализует оба трейта поверх `RetainedCapture`, которая сейчас закрыта `cfg(test)`:
  холодный рендерер и рендерер окна делят только устройство; печать Command IR холодной записи
  текстом без смещений буферов, позиций атласа и идентификаторов текстур. (4) Приёмник окна с
  рендерером в ките хранит картинку: каждый принятый кадр отдаёт `Present::present` с damage
  от `RasterBase`, счётчики кадра суммирует там же, где остальные разделы отчёта; швы `Raster`
  и `Pixels` в слепке; `recompute` сравнивает сохранённую картинку с холодным кадром. (5) Новые
  цели добавлены в оба шага readback в `ci.yml`, к PR приложен прогон полной полосы.
- **Проверка:** строка `Pixels` таблицы LV2 на рендерере кита, который хранит первую картинку,
  без адаптера; `a_frame_s_damage_is_composed_in_one_place` (`flui-layer`); в `flui-engine`:
  `a_window_s_renderer_draws_what_a_cold_one_draws`,
  `a_stale_kept_image_parts_from_the_cold_frame`, `present_counts_what_the_capture_counted`,
  `a_cold_draw_leaves_the_window_s_renderer_alone`,
  `a_raster_record_survives_what_was_drawn_before` (W9); строки `Raster` и `Pixels` в
  `a_planted_change_moves_its_seam_and_its_readers`; три строки вины таблицы движка с
  подложенным дефектом (W8); W1 закрыт на 8 из 8.
- **Опыт:** X7.

### LV6. Золотой набор примитивов движка

- **Что:** цель `golden` в `flui-engine` на держателе TP20: примитив × атрибут кисти × клип ×
  преобразование, по образцу `CanvasCompareTester`
  (`flutter/flutter@3.50.1 engine/src/flutter/display_list/testing/dl_rendering_unittests.cc:910`).
- **Проверка:** подложенная ошибка в одном шейдере меняет снимки только своего примитива; шаг
  идёт в один поток рядом с шагом снимков TP20; на адаптере, отличном от названного, набор
  отвечает `CannotVerify`.

### LV8. Корпус чисел Flutter

- **Что:** `crates/flui-objects/tests/fixtures/flutter-3.50.1/`: `cases.json` (деревья и
  ограничения, единственный источник случаев), Dart-тест в `generator/`, который пишет
  `layout.json` (случаи с ответом Flutter: смещение от корня и размер каждого узла), и табличный
  тест `flui-objects` над `RenderTester` (`tests/harness/flutter_corpus.rs`).
- **Опыт:** X5.
- **Проверка:** не меньше 60 случаев (W7); каждое расхождение закрыто дефектом или строкой
  `departs` с причиной.
- **Остаток:** `layout.json` с машины владельца и снятие `#[ignore]`; случаи baseline и слайверов
  списка и сетки, когда читатель корпуса строит их узлы.

### LV9. Счётчики растра в отчёте и группировка сдвинувшихся ключей

- **Что:** отказ `Baselines::hold` печатает сдвинувшиеся ключи группами по разделу отчёта,
  который объявляет счётчик (build, pipeline, scene, raster); `Frame::report` у окна с
  рендерером получает раздел `raster` (счётчики, которые вернул `Present::present`, по кадрам
  того же хода часов, что и остальные разделы), и сценарий с рендерером
  отдаёт его ключи в `Baselines::hold`. Существующие файлы и ключи не меняются.
- **Проверка:** `a_hold_names_the_section_of_each_moved_key`; ни один существующий файл базы
  не тронут; `a_report_s_raster_section_covers_the_frames_of_its_move`; сценарий с рендерером,
  в котором подложенная лишняя запись куска сдвигает только
  ключи `raster`.

### LV10. `flui test --capture` и документы

- **Что:** флаг и каталог по умолчанию; раздел «Поиск слоя» в `docs/testing.md` с порядком для
  движка и для хоста (ADR-0406 §5: воспроизведение записи ввода на headless-хосте, сверка с
  нативной записью, очертание с устройства); строка
  «Current forms» про слепок; пункт ADR-0406 в `docs/gaps.md` снят, запись `Implemented`.
- **Проверка:** шаги docs-полосы зелёные; `flui test --capture` на двух коммитах даёт пары
  каталогов, которые читает `diff -r`.

### LV11. Цель `perf` движка

- **Что:** цель `perf` в `flui-engine` (ADR-0396 §5): сценарии рисуют сцены без render-объектов
  над ними через `RetainedCapture` и держат счётчики растра; первый набор: первый кадр сцены
  из 1 000 кусков, перекраска одного куска из 1 000, частичный кадр с одним прямоугольником
  damage, прокрутка на один экран.
- **Опыт:** X6.
- **Проверка:** файлы базы сценариев; подложенный промах кэша записей сдвигает
  `chunks_recorded` и `recording_cache_hits` своего сценария и ничего в сценариях слоёв выше.
