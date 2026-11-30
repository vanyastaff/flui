# layer-verification: задачи

- **Статус:** утверждена 2026-11-30 (решение координатора по поручению владельца). Сделано:
  ADR-0406, эта спека, правило закрепления в `AGENTS.md`. Следующая задача: LV1.
- **Дизайн:** [design.md](design.md); требования: [requirements.md](requirements.md); решение:
  [ADR-0406](../../../adr/ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
- **База:** `main` @ `af8d59a`. Имена сняты поиском; перед правкой сверить.

## Правила исполнения

- Задача это один PR или два; `main` после каждого собирается и проходит CI.
- Изменение в `flui-rendering` и `flui-engine` это фича `testing` или тесты крейта; задача,
  которая их трогает, ждёт решения координатора о том, что это не изменение конвейера, и тело её
  PR называет это решение. Задача, которой этого мало, останавливается.
- Опыт снимается в задаче, которая его ставит; его число записывается в
  [design.md](design.md), а число, меняющее решение, в ADR-0406.
- `crates/flui-testing/src/frame.rs` и `scenario/tester.rs` правит и тред платформы
  тестирования; перед задачей сверить с ним, кто сейчас пишет эти файлы.

## Задачи

| Задача | Состояние | Зависит от |
|---|---|---|
| LV1. Слепок кадра | не начата | `Frame` из TP4 (на `main`) |
| LV2. `recompute` | не начата | LV1 |
| LV3. Пересчёт в конце теста | не начата | LV2; опыты X2, X3 |
| LV4. Перекрёстные проверки | не начата | LV1; опыт X4 |
| LV5. Движок под тестом: `Raster` и `Pixels` | не начата | TP20; LV2 |
| LV6. Золотой набор примитивов движка | не начата | TP20 |
| LV7. Контракт intrinsic в ките | не начата | нет |
| LV8. Корпус чисел Flutter | не начата | нет |
| LV9. Счётчики растра в отчёте и группировка сдвинувшихся ключей | не начата | LV5 для раздела `raster` |
| LV10. `flui test --capture` и документы | не начата | LV1, LV2 |
| LV11. Цель `perf` движка | не начата | LV5; опыт X6 |

### LV1. Слепок кадра

- **Что:** `Seam` с `reads`, `FrameCapture`, `CaptureHeader`, `Divergences` в
  `flui_testing::frame`; `Frame::capture` без хода владельца; записи `Build`
  (`flui_view::testing`), `Configuration` и `Layout` (печать `render_snapshot`, ограничения
  рядом с размером), `Paint` (чтение содержимого границ в `flui_rendering::testing`),
  `Semantics`, `Scene`; `write` и `try_read` вне `wasm32`; каталог по тесту и тестеру; слепок
  `failed` в паникующей форме глагола, `end` в `finish` по `FLUI_TEST_CAPTURE_EVERY`.
- **Опыт:** X1.
- **Проверка:** `captures_of_two_mounts_of_one_view_are_equal`,
  `a_frame_reached_by_patches_and_the_frame_painted_whole_capture_alike`,
  `a_capture_survives_its_text`, `a_planted_change_moves_its_own_seam_first` (строка на шов),
  `two_tests_and_two_testers_write_apart`, `measure_counts_no_capture`; compile-fail `capture` на
  `Tester` над обобщённым `Connection`; ожидаемая ошибка `try_`-формы файлов не оставляет.

### LV2. `recompute`

- **Что:** `Tester::recompute` и `try_recompute` над `request_reassemble`; `Recomputation`;
  `TestError::Stale` с диагнозом и `TestError::NotRecomputed`.
- **Проверка:** `a_planted_stale_result_is_named_at_its_seam`, строка на строку таблицы
  ADR-0406 §3 без `Pixels`: вид с нечистым `build`; элемент с пропущенной зависимостью;
  render-объект, сменивший размер без метки layout; сменивший цвет без метки paint; сменивший
  подпись без метки семантики; узел сцены, оставленный патчем. Подложенные объекты живут в китах
  своих слоёв. `recompute_of_a_hidden_window_is_refused`; compile-fail `recompute` на обобщённом
  `Connection`; тест, что удержанная тестом фоновая работа остаётся удержанной.

### LV3. Пересчёт в конце теста

- **Что:** зонд X2 и X3 по трём наборам. Если W4 и W5 выполнены: новая запись, которая меняет
  порядок проверок конца ADR-0400 §7 (место `recompute` до его `settle`, форма отказа от него с
  причиной, ответ `cannot_verify` у `Device` и `AppRun`), и её реализация. Если нет: числа в
  design.md и ADR-0406, `recompute` остаётся глаголом, задача закрыта.
- **Проверка:** числа X2 и X3 в design.md; дефекты, найденные зондом, починены своими PR.

### LV4. Перекрёстные проверки

- **Что:** две проверки из design.md зондом по наборам; вошедшие без ложных отказов
  добавляются той же записью, что и LV3.
- **Опыт:** X4.
- **Проверка:** на проверку тест с подложенным расхождением; число ложных отказов в design.md.

### LV5. Движок под тестом: `Raster` и `Pixels`

- **Что:** шов `Rasterize` из ADR-0406 §5 (`present`, `kept`, `rasterize_cold`, `take_counts`)
  в `flui_testing::golden` и его реализация в фиче `testing` движка поверх `RetainedCapture`,
  которая сейчас закрыта `cfg(test)`; печать Command IR холодной записи текстом без смещений
  буферов, позиций атласа и идентификаторов текстур; окно с рендерером отдаёт ему каждую
  принятую публикацию; швы `Raster` и `Pixels` в слепке; `recompute` сравнивает сохранённую
  картинку с холодным кадром.
- **Проверка:** седьмая строка таблицы LV2 на рендерере кита, который хранит первую картинку,
  без адаптера; в `flui-engine`: `the_seam_draws_what_a_cold_capture_draws`,
  `a_stale_kept_image_parts_from_the_cold_frame`, `the_seam_counts_what_the_capture_counted`,
  `a_raster_record_survives_what_was_drawn_before` (W9); строки `Raster` и `Pixels` в
  `a_planted_change_moves_its_own_seam_first`; четыре строки таблицы движка с подложенным
  дефектом (W8); W1 закрыт на 8 из 8.
- **Опыт:** X7.

### LV6. Золотой набор примитивов движка

- **Что:** цель `golden` в `flui-engine` на держателе TP20: примитив × атрибут кисти × клип ×
  преобразование, по образцу `CanvasCompareTester`
  (`flutter/flutter@3.50.1 engine/src/flutter/display_list/testing/dl_rendering_unittests.cc:910`).
- **Проверка:** подложенная ошибка в одном шейдере меняет снимки только своего примитива; шаг
  идёт в один поток рядом с шагом снимков TP20; на адаптере, отличном от названного, набор
  отвечает `CannotVerify`.

### LV7. Контракт intrinsic в ките

- **Что:** функция `flui_rendering::testing`, которая сверяет intrinsic узла с размером, который
  даёт layout, запросами мимо кэша; вызов в каталоге `render_object_harness`.
- **Проверка:** подложенный render-объект с несогласованным intrinsic отказан; счётчики layout и
  метки дерева до и после проверки равны (`an_intrinsic_check_leaves_the_layout_caches_alone`);
  дефекты, найденные в каталоге, чинятся своими PR.

### LV8. Корпус чисел Flutter

- **Что:** `crates/flui-objects/tests/fixtures/flutter-3.50.1/layout.json`, Dart-тест, который
  его порождает, табличный тест `flui-objects` над `RenderTester`.
- **Опыт:** X5.
- **Проверка:** не меньше 60 случаев (W7); каждое расхождение закрыто дефектом или строкой
  `departs` с причиной.

### LV9. Счётчики растра в отчёте и группировка сдвинувшихся ключей

- **Что:** отказ `Baselines::hold` печатает сдвинувшиеся ключи группами по разделу отчёта,
  который объявляет счётчик (build, pipeline, scene, raster); `Frame::report` у окна с
  рендерером получает раздел `raster` из `Rasterize::take_counts`, и сценарий с рендерером
  отдаёт его ключи в `Baselines::hold`. Существующие файлы и ключи не меняются.
- **Проверка:** `a_hold_names_the_section_of_each_moved_key`; ни один существующий файл базы
  не тронут; сценарий с рендерером, в котором подложенная лишняя запись куска сдвигает только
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
