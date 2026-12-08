# render-scaling: задачи

- **Статус:** утверждена 2026-11-11; исполнение. Вне дорожек слиты RS20–RS23 (дорожка E, у RS22 остаток). Сделано: RS1, RS3, RS4, RS5, RS6, RS7, RS8, RS9, RS14, RS15a, RS15b, RS15c1, RS15c2, RS17, RS18, RS16, RS19a, RS19b, RS2, RS8c (update с записанным разрывом), RS10, RS11, RS12, RS13; из RS19c удалена ось `GpuResourceGeneration`.
  Update RS8 выше 1,6× принят автором спеки. `RasterOwner` и `RasterHandle` удалены (#2593); RS18: веб рисует слотом того же исполнителя, старый `RasterBackend` удалён, `SlotBackend` переименован в `RasterBackend`.
- **Design:** [design.md](design.md); требования и ворота G1–G7: [requirements.md](requirements.md)
- **База:** `main` @ `da69efa`. Пути и строки в ADR даны на `e5ba8fe8f`; перед правкой сверить.

## Правила исполнения

- Задача = ветка = PR, проверки по `AGENTS.md`, «Checking a change», «Before each push» и «Before a merge».
- PR не добавляет ADR. Если шаг не строится без решения, которого в ADR-0304, ADR-0305 и ADR-0306
  нет, исполнитель останавливается и присылает вопрос координатору.
- Тест задачи падает при откате её производственной правки. Имена тестов взяты из разделов
  Confirmation трёх ADR; менять имя можно только вместе с ADR.
- Счётчик сцены или конвейера, названный в задаче, добавляется в таблицу `COUNTERS` у `FrameReport` (`crates/flui-testing/src/frame_report.rs`) и в
  `crates/flui-widgets/perf/baseline/` тем же PR; изменение чужих строк baseline объясняется в
  теле PR построчно. Счётчик движка добавляется в `RasterCounters`, и его ворота читает тест движка
  на lavapipe (design.md, «Счётчики»).
- Каждый PR правит пункт своего ADR в `docs/gaps.md`: убирает построенное и называет остаток.
  PR, после которого пункт пуст, удаляет его и ставит записи `Implemented (дата)`.
- Снимок `*.snap` перегенерируется только там, где задача это разрешает явно.
- GPU-тесты идут под `cargo xtask gpu-test` (lavapipe, llvmpipe); тело PR называет платформы, на
  которых изменение ещё не запускалось.
- RS5, RS8 и RS15 перед слиянием ревьюит тред «Исправить курс и обогнать аналоги».

## Дорожка D: display list (ADR-0306)

### RS1. Неконечный ввод, `draw_picture`, порядок очистки

- **Что:** ADR-0306 §4 (отказ неконечному вводу при записи, по виду операции, со счётчиком
  `non_finite()`), §6 (удалить `Canvas::draw_picture`, composer переходит на `append_isolated`),
  §7 (`clear` сначала сбрасывает кэшированные границы, потом роняет команды).
- **Где:** `crates/flui-painting/src/canvas/drawing.rs`, `display_list/mod.rs`,
  `crates/flui-rendering/src/pipeline/owner/paint.rs` (splice), `crates/flui-engine`.
- **Тесты:** `a_non_finite_op_is_refused_by_kind`,
  `a_destructor_that_panics_during_reset_leaves_the_canvas_empty` (`recording_contract`);
  `a_non_finite_op_is_omitted_and_the_frame_draws`; `inline_picture_replay_owns_its_root_clips`
  переписан над `append_isolated`.
- **Ворота:** снимки paint без перегенерации; `rg draw_picture crates packages docs` пуст.
- **Зависит:** нет. **Размер:** M.

### RS2. Интернированные трансформы и размер операции

- **Что:** ADR-0306 §1, §2, §5 и ADR-0333: команда это приватный `TransformId` и `DrawOp`; геометрия
  локальная `f64`; `Path`, `DRRect`, `ImageRegion`, `ImageFiltered` держат `PayloadId<T>` в буфер
  payload'ов списка; две `const`-проверки размера; читатель отдаёт трансформ и операцию.
- **Где:** `crates/flui-painting/src/display_list/command.rs`, `paint/path.rs`,
  `crates/flui-engine/src/layers/dispatcher.rs` и читатели display list.
- **Тесты:** `ops_under_one_transform_share_its_entry`, `appended_commands_keep_their_transforms`,
  `re_recording_a_warm_list_with_payloads_allocates_nothing`, `appended_payloads_follow_their_commands`.
- **Ворота:** G7; бенч `flui-rendering/benches/paint.rs` по инструкциям не хуже базы; снимки paint
  без перегенерации.
- **Зависит:** RS1. **Размер:** L.

## Дорожка S: сцена (ADR-0304)

### RS3. `Region` и исчерпывающий `DamageRegion`

- **Что:** ADR-0304 §5: `DamageRegion { Unchanged, Region, Full(FullReason) }`, `Region` до 8
  непересекающихся прямоугольников, `DamageRect::try_covering`, `FullReason`, `ResyncReason`.
  Производитель пока прежний (`LayerDiffer` даёт один прямоугольник как `Region` из одного), движок
  планирует по рамке региона. Удалить wildcard-ветку в бывшем `raster_owner.rs`.
- **Где:** `crates/flui-layer/src/scene_snapshot.rs`, `crates/flui-engine/src/frame/damage.rs`,
  бывший `raster_owner.rs`, `crates/flui-app/src/app/raster_lane.rs`.
- **Тесты:** таблица `region_contract` (`a_ninth_rect_merges_the_cheapest_pair`,
  `merged_rects_stay_pairwise_disjoint`, `a_non_finite_rect_escalates_to_full`,
  `full_keeps_its_first_reason`); `union_table` и `bounds_round_outward_with_aa_margin` переписаны.
- **Ворота:** ни одного `_ =>` над `DamageRegion`, `FullReason`, `ResyncReason`;
  `tests::damage_readback` проходят без правки ожиданий.
- **Зависит:** нет. **Размер:** M.

### RS4. Кусок принадлежит одному render-объекту

- **Что:** ADR-0304 §2, первая половина: composer запечатывает открытый прогон при смене рисующего
  render-объекта. Запись `RenderId` того, кто толкнул эффект, уходит в RS8: её единственный
  читатель, корреляция последователя в `BoundaryRecord`, появляется там.
- **Где:** `crates/flui-rendering/src/pipeline/owner/paint.rs` (слияние прогонов).
- **Тесты:** `a_picture_run_holds_one_render_objects_output` (новый, `flui-rendering/tests`).
- **Когда:** в одной серии с RS8, сразу перед его производителем патчей и в тот же день. На
  сегодняшней пересадке `LayerTree` захват клонирует по картинке на лист:
  `paint/rotated_box_turn_change/inline` при N = 1 000 даёт update 3.13 µs → 50.0 µs и repaint
  478 µs → 676 µs, а `slide_transition_tick.layers_reused` 1 → 30. Читателя у кусков по владельцу
  до RS8 нет: RS5–RS7 строят модель сцены в `flui-layer` из тестовых патчей.
- **Ворота:** вместе с RS8 update и repaint `paint/rotated_box_turn_change/inline` при N = 1 000 не
  хуже main (3.13 µs, 478 µs, в пределах шума), `slide_transition_tick.layers_reused` не больше 30;
  readback без изменений; снимки paint перегенерируются только в границах прогонов. Если RS8 не
  возвращает update, слияние останавливается и вопрос о зерне ADR-0304 §2 идёт автору спеки.
- **Зависит:** нет; сливается с RS8. **Размер:** M.

### RS5. Персистентная таблица, `SceneVersion`, `apply` с проверкой

- **Что:** ADR-0304 §1–§3: таблица с копированием пути (форма в [design.md](design.md)),
  `SceneVersion`, `SceneNodeId`, `BoundaryContent`, `Entry`, `Chunk`, `ContentVersion`, `Lineage`,
  `Placement::try_new`, `SceneOp`, `SceneWriter`, `SceneOwner::apply` с проверкой «всё или ничего»
  и `SceneError`; три индекса (ссылки, пользователи текстур, узлы с фильтрами);
  `SceneVersion::flatten()` за фичей `testing`. Damage в этой задаче всегда `Full(FirstFrame)`, после
  `renew` `Full(Resync(_))`. Корень сцены владелец создаёт сам, `Retire` корня отказывает.
  Границы (`BoundaryContent::bounds`, `subtree_bounds`), `filters` и `Chunk::reads_destination`
  нужны только следу и `read_closure` и приходят с RS6.
- **Где:** новые модули `crates/flui-layer/src/scene/`; `Lineage` минтит `AtomicIdMint` со строкой
  `counter` в `globals` манифеста `flui-layer`.
- **Тесты:** модельная проверка таблицы против `BTreeMap` и разделение поддеревьев по
  `Arc::ptr_eq`; из `scene_apply_contract`: `a_slot_naming_its_own_ancestor_is_refused`,
  `a_stale_generation_is_refused`, `a_node_named_by_two_slots_is_refused`,
  `a_refused_patch_leaves_the_version_and_log_unchanged`, `a_node_of_another_owner_is_refused`; из
  `content_version_contract`:
  `a_replaced_owner_never_reports_unchanged`,
  `an_exhausted_mint_renews_the_lineage_and_publishes_full`.
- **Ворота:** стоимость `apply` зависит от патча, а не от размера сцены (`scene_table_cost`, счётчик
  копий в тесте): (1) патч из k операций копирует не больше k × высота узлов таблицы, где высота
  равна ceil(log32(ёмкость)), на 100, 1 100, 30 000 и 100 000 узлах; (2) на одной высоте те же
  операции копируют одно и то же число узлов при любом числе узлов (1 100 против 30 000,
  равенство); (3) k операций в одном листе копируют один путь, то есть высоту узлов; (4) высота не
  фиксируется, рост на границе ёмкости (1 024 → 1 025 слотов) добавляет по одному новому узлу на
  уровень и ничего не копирует; (5) `Publish` родителя с теми же слотами и одним новым копирует
  одно и то же число узлов при 40 и 1 000 детях; (6) перерисовка с теми же ссылками и текстурами не
  пишет индексы; (7) новая граница над поддеревом из n узлов обновляет n + 1 глубину
  (`depth_updates`). `send-impls` без новых строк.
- **Зависит:** нет. **Размер:** L. **Ревью сильной модели.**

### RS6. Damage как след патча, `read_closure`, последователи

- **Что:** ADR-0304 §4 и §6: след `Publish`, `Place`, `Retire`; `BoundaryContent::bounds`,
  `subtree_bounds` с ростом вверх, `filters` и `Chunk::reads_destination`;
  разрешение последователей после операций; одна функция `read_closure` с замыканием до
  неподвижной точки; правила `differ.rs:480-507` и `frame_protocol.rs:215-300` удаляются, оба
  места зовут `read_closure`.
- **Где:** `crates/flui-layer/src/scene/`, `damage/differ.rs`,
  `crates/flui-engine/src/frame/protocol.rs`.
- **Тесты:** `a_place_damages_the_subtree_under_both_placements`,
  `an_effect_chain_change_damages_every_slot_under_it`,
  `a_follower_resolves_after_its_leaders_boundary_moves_parents`;
  `the_renderer_kernel_stays_inside_read_closure`; property-тест
  `patch_damage_covers_diff_damage` с подсаженным патчем, теряющим след одной операции.
- **Ворота:** property-тест на 10 000 случаев зелёный и красный на подсаженном дефекте; счётчики
  `followers_resolved`, `scene_depth_updates`.
- **Зависит:** RS3, RS5. **Размер:** L.

### RS7. Журнал ожидания, публикация и подтверждение

- **Что:** ADR-0304 §7 на стороне владельца: `PendingLog` на 16 записей со сворачиванием двух
  старейших, `publication()`, `completed()` (только вперёд, чужая линия игнорируется, заменённое
  содержимое освобождается после фиксации состояния), `renew()`, `SurfaceKey`.
- **Где:** `crates/flui-layer/src/scene/owner.rs`.
- **Тесты:** таблица `pending_log_contract` (все пять строк ADR).
- **Ворота:** счётчик `pending_log_folds`; `Drop` заменённого содержимого, который зовёт владельца
  снова, не находит заимствований (тест с пробой повторного входа).
- **Зависит:** RS6. **Размер:** M.

### RS8. Paint пишет патч, runtime публикует версию

- **Что:** ADR-0304 §8 и производящая половина §7: `PipelineOwner::run_frame` берёт `SceneWriter`,
  красит только границы из очереди, чистая сдвинутая граница даёт `Place`, `BoundaryRecord` вместо
  захватов ADR-0253 §2 с `RenderId` того, кто толкнул каждый эффект (вторая половина RS4), граница с
  `Leader` или `Follower` удерживается; `FrameSink::submit`
  принимает `ScenePublication`; `SceneSnapshot` несёт `base` и `SceneVersion`; полоса растра
  принимает damage по базе и отдаёт движку `Scene` из `flatten()` (временный остаток, см. design).
  Удаляются сборка `LayerTree` в paint, `ContentToken`, `BoundaryStamp`, производственный вызов
  `LayerDiffer`. Отказ патча и паника в paint идут по ADR-0304 §10.
- **Где:** `crates/flui-rendering/src/pipeline/owner/paint.rs`, `crates/flui-runtime/src/sink.rs`,
  `ui_runtime/frame.rs`, `crates/flui-app/src/app/raster_lane.rs`,
  `crates/flui-layer/src/scene_snapshot.rs`, `tree/stamp.rs`, `crates/flui-testing`.
- **Тесты:** `a_clean_boundary_emits_no_operation`,
  `a_paint_panic_applies_no_patch_and_keeps_the_presented_version`,
  `a_boundary_holding_a_leader_is_retained`,
  `a_boundary_painted_alone_reads_the_anchor_its_parent_gave_it`,
  `a_refused_submit_keeps_its_damage_owed`, `a_refused_patch_rebuilds_under_a_new_lineage`,
  `a_hot_reload_renews_every_scene_lineage`, `a_base_mismatch_renders_full`;
  `retained_frames_match_a_full_repaint_over_random_trees_and_marks` сравнивает `flatten()`.
- **Ворота:** сценарий `caret_blink_in_10k_list`: `nodes_painted` и `scene_ops` равны на 1 000 и
  10 000 элементов; `damage_rects`, `damage_full`, `scene_nodes_visited` введены;
  `scene_depth_updates` показан на кадре, где начало opacity или slide вставляет границу над
  большим поддеревом (заметный скачок возвращает вопрос о хранении глубины автору спеки); счётчик
  аллокаций кадра показывает, что `apply` с N записями на одну текстуру или одну ссылку аллоцирует
  столько же, сколько с одной (корзина индекса расширяется на месте); readback-наборы
  без правки ожиданий.
- **Зависит:** RS4 (в той же серии), RS7. **Размер:** XL. **Ревью сильной модели.**
- **Серия:** три PR, каждый зелёный сам по себе. Первый: RS4 (сливается только после зелёного
  второго). Второй: производитель патчей с публикацией и удалением старых форм выше; общие ворота
  RS4 меряются на его голове. Третий: RS8c. Конвертера `LayerTree` → `SceneVersion` нет: он стоил
  бы O(сцена) дважды на кадр и уходил бы следующим PR. Если второй выходит за 3 000 строк диффа,
  от него отделяется проводка `BoundaryRecord` и `SceneWriter` за прежней сборкой дерева, без
  второго производственного пути: публикует по-прежнему старый.

### RS8c. Буферы paint и сборки сцены живут между кадрами

- **Что:** `Vec<FragmentOp>` нарисованного узла, команды display list, буферы патча и детей слоёв
  сохраняют ёмкость между кадрами (профиль: `paint.rs` `FragmentOp::Child`/`Push`/`Run`,
  `display_list/mod.rs` `commands.push`, `paint.rs` списки границ). Обновление слоёв ставит в
  патч только новое содержимое границы и её место (`Refreshed::Patched`), а не копию
  `BoundaryRecord`; цепочка узлов (`Geometry::node_links`) читает запись каждого узла один раз.
  Кэша `node_links` на границу нет: `effects_damage` уже читает цепочку один раз на версию, а при
  неизменной цепочке один раз на обе (`chain_kept`, `crates/flui-layer/src/scene/footprint.rs`).
- **Ворота:** строка baseline, которую проверяет задание `test`, падающая на коде до пулов: 0 аллокаций paint
  и сборки сцены на `slide_transition_tick` и на кадре без изменений; update
  `paint/rotated_box_turn_change/inline` 2.13 / 3.08 / 12.7 µs при N = 1 / 1 000 / 10 000, а цель,
  которую не взять, получает в строке статуса причину и разбивку callgrind.
- **Зависит:** RS8. **Размер:** M.

### RS9. Движок обходит версию

- **Что:** ADR-0304 §9, первая половина: движок идёт по удержанной версии и отсекает узлы по
  следу поддерева; `flatten()` и `LayerDiffer` уходят за `testing`; самолечения перекрытия нет: damage
  замкнут над куском, читающим цель (§6), и такой кусок перерисовывается целиком.
- **Где:** `crates/flui-engine/src/renderer.rs`, `layers/walk.rs`, `frame/protocol.rs`,
  `crates/flui-app/src/app/raster_lane.rs`.
- **Тесты:** `a_raster_panic_renders_the_next_frame_in_full`; существующие
  `latest_frame_wins_and_superseded_damage_folds_into_the_survivor` (`engine_it executor`) и
  `a_moved_box_repaints_its_old_and_new_positions_only` остаются.
- **Ворота:** G3 без `chunks_recorded`; `scene_nodes_visited` в `caret_blink_in_10k_list` равен на
  двух размерах; `rg 'flatten\(' crates --glob '!**/tests/**'` находит только определение за
  `testing`.
- **Зависит:** RS8. **Размер:** L.

### RS10. Непоказанный кадр повторяется из удержанной версии

- **Что:** ADR-0304 §7, последний абзац: повтор после `NotShown` публикует удержанную версию;
  `mark_needs_full_repaint_for` уходит из повтора ADR-0068 §3, `wake_frame()` остаётся.
- **Тесты:** `a_frame_not_shown_is_retried_from_the_held_version`.
- **Ворота:** G6: `nodes_painted = 0` в perf-сценарии `not_shown_retry`; `chunks_recorded = 0` у полного кадра той же версии после кадра, упавшего после начала, в тесте движка `a_frame_not_shown_is_retried_without_recording`.
- **Зависит:** RS9. **Размер:** S.

### RS11. Регион перерисовывается по прямоугольникам

- **Что:** ADR-0304 §9: проход на прямоугольник региона, свой scissor и своё отсечение на
  прямоугольник; каждый sink применяет damage публикации, включая веб.
- **Где:** `crates/flui-engine/src/frame/protocol.rs`, `retained_target.rs`, `damage.rs`.
- **Тесты:** readback-строка `region_frames_match_a_full_frame` (два угла, полупрозрачное между).
- **Ворота:** G2; счётчик `region_passes`.
- **Зависит:** RS9. **Размер:** M.

### RS12. Кэш записей

- **Что:** ADR-0304 §9: `RecordingKey { content, raster, ambient, epoch }`, сдвиг на целые пиксели
  при воспроизведении, вставка после завершённой записи, вытеснение под бюджетом 64 МиБ,
  `ResourceEpoch`; при `FLUI_DAMAGE=off` кэш не читается.
- **Где:** `crates/flui-engine/src/record/command_ir.rs`, `renderer.rs`, новый модуль кэша.
- **Тесты:** `a_cached_chunk_replays_the_command_stream_it_recorded`,
  `a_chunk_moved_by_whole_pixels_hits_the_recording_cache`,
  `an_atlas_reset_misses_every_cached_recording`.
- **Ворота:** G1 целиком, G3, G4, G6, половины движка в тестах движка на lavapipe; счётчики
  `RasterCounters` (`nodes_entered`, `cull_tests`, `chunks_recorded`, `region_passes`), `recording_cache_hits`,
  `recording_cache_evictions`, `recording_cache_bytes`.
- **Зависит:** RS9, RS2 (состояние клипа применяется при воспроизведении). **Размер:** L.

### RS13. Текстуры, canvas-слой, оверлей и ввод читают версию

- **Что:** ADR-0304 §8 (конец) и §9 (конец): кадр текстуры повреждает только своих пользователей;
  оверлей производительности версионируется (canvas-слой удалён: картинка — единственный лист
  рисования); input regions, наблюдение
  за лидерами и hit-test последователей читают применённую версию; ссылка инспектора называет узел
  его `SceneNodeId`, в котором уже есть lineage.
- **Тесты:** `a_texture_frame_damages_only_its_users`; оверлей без изменения чисел
  публикуется без damage (`the_overlay_records_its_readout_only_when_it_changes`).
- **Ворота:** пункт ADR-0304 в `docs/gaps.md` пуст и удалён.
- **Зависит:** RS12. **Размер:** M.

## Дорожка G: GPU-контекст (ADR-0305)

### RS14. `GpuContext` и исполнитель inline, headless на слотах

- **Что:** ADR-0305 §1, §10 (inline), §11: один `GpuContext` (`Send`, `!Sync`) у исполнителя растра;
  `HeadlessRenderer` рисует через offscreen-слоты. Оконные раннеры пока на `Renderer`.
- **Тесты:** `every_slot_shares_one_device_one_glyph_atlas_and_one_pipeline_per_format`;
  `static_assertions` у типа.
- **Ворота:** G5; без нового `static`, `unsafe impl Send` и позиции `Send`/`Sync` в API (их держит читатель, ADR-0371, ADR-0375).
- **Зависит:** нет. **Размер:** L.

### RS15. Фабрика поверхностей, команды слота, расчёт по штампу

- **Что:** ADR-0305 §2–§6 без удаления оси ресурсов (она в RS19): `SurfaceFactory` (`!Send`),
  закрытые команды слота, расчёт кадра по штампу, темп и `SurfaceGeneration` на слот. PR идут в
  порядке (a), (c1), (c2), затем RS16, затем (b): (a) исполнитель, команды и кольцо расчётов в
  `flui-engine`; (c1) `DisplayConnection` каждого хоста и `OwnerPlatform::display_connection`;
  (c2) `SurfaceFactory`, `bootstrap` и оконные слоты, где отказ resize повторяется только после
  паники или переходной ошибки, а размер, который backend отклоняет всегда, пишет warn один раз;
  (b) `Queued`, `settle_frame` и выпуск `FrameEpoch` в `flui-runtime`. (b) идёт после RS16,
  потому что до потока растра `Queued` некому отвечать: RS16 сдаёт inline-вердикт тем же типом
  результата и через тот же один вход рантайма, которым (b) примет `Queued`, а эпоху, которую пока
  штампует дорожка `flui-app`, читает в одном месте, и (b) переносит это место в рантайм.
- **Тесты:** `a_surface_targets_display_equals_the_platforms_connection` (c1: X11 под `Xvfb`, Wayland
  под `weston`, headless); compile-fail `surface_factory_is_owner_local`,
  `surface_factory_rejects_borrowed_window`;
  `a_full_lifecycle_queue_returns_the_command`, `a_stale_slot_id_is_refused_after_detach`,
  `a_superseded_scene_is_dropped_after_the_inbox_lock_is_released`,
  `a_full_settlement_ring_holds_the_next_frame`,
  `a_stopped_executor_settles_every_pending_frame_failed`;
  `a_queued_frame_settles_by_its_stamp_and_a_stale_settlement_is_ignored` (`flui-runtime`);
  протокольные тесты бывшего `raster_owner` переписаны на слот (список в ADR-0305, Confirmation).
- **Ворота:** все перечисленные тесты; в `RasterExecutor`, слоте и `RasterHost` нет `Mutex`;
  единственный замок у inbox слота, держится только на обмен значений.
- **Зависит:** RS14; (b) ещё и RS16. **Размер:** L. **Ревью сильной модели.**

### RS16. Настольные раннеры на слотах

- **Что:** Win32, AppKit, Wayland и X11 раннеры `flui-app` работают через слоты; удаляются
  `with_backend`, `Arc<Mutex<RasterLane>>` и замыкание-хук; у окна нет своего `Renderer`.
- **Тесты:** `executor::a_slot_that_is_not_shown_settles_not_shown_and_redraws_in_full_when_shown` (решение «не рисовать скрытый слот» принимает исполнитель до рендера, поэтому текстура поверхности не берётся).
- **Ворота:** `rg 'Arc<Mutex<RasterLane>>|with_backend' crates` пуст; два окна примера делят один
  device (G5 через оконный путь на Linux CI).
- **Зависит:** RS15a, RS15c, RS9. **Размер:** L. Windows и macOS: проверка типов и ночной раннер.

### RS17. Android и iOS на слотах

- **Что:** те же правки в мобильных раннерах.
- **Ворота:** кросс-проверка типов обеих целей; строки в `platform-parity.toml` не повышаются до
  прогона.
- **Зависит:** RS16. **Размер:** M.

### RS18. Web на inline-исполнителе

- **Что:** `DirectSink` удаляется; web рисует через тот же исполнитель и применяет damage
  публикации.
- **Ворота:** wasm-набор CI; `rg DirectSink crates docs` пуст.
- **Зависит:** RS16. **Размер:** M.

### RS19. Паника на команду, пересборка устройства, остановка, замер доли растра

Три части: (a) и (b) живут в `gpu_context.rs` и `executor/`, ничего в `flui-app`, и
проверяются inline на потоке владельца так, чтобы тот же код был верен после переезда исполнителя
на поток растра; (c) ждёт RS16.

- **(a) Что:** ADR-0305 §7 и §9 в движке. Паника кадра сдерживается на команду и стоит общих
  кэшей (атлас глифов, кэши изображений и путей, пулы), но не пайплайнов: библиотека пайплайнов и
  пайплайны blit переживают раскрутку. `shutdown` дожидается каждой отправки, увидевшей
  исполнитель работающим, затем осушает очередь жизненного цикла и роняет её (`Receiver` в
  `Option`): принятый `Attach` получает ответ, а не остаётся `Attaching`, поздний получает `Gone`.
- **(a) Тесты:** `a_panic_in_one_slot_rebuilds_the_shared_caches_and_keeps_the_pipelines` (две
  паники в одном ходу, у каждого слота своя, следующий ход рисует оба слота),
  `a_send_racing_the_stop_is_drained_or_handed_back`, `a_command_sent_during_the_stop_comes_back_gone`.
- **(b) Что:** ADR-0305 §8 в движке: `DeviceHealth` контекста с отсрочкой и потолком ADR-0267,
  пересборка устройства на том же instance с сохранением поверхностей, перенастройка каждого
  оконного слота; кадр, проштампованный до пересборки, отклоняется по поколению, как после
  restore; размер в ожидании или отклонённый держит барьер через пересборку; неудачная пересборка
  оставляет типизированную ошибку, которую видит владелец, а не цикл повторов; `RetryDevice`.
- **(b) Тесты:** `a_device_rebuild_keeps_the_surfaces_and_redraws_every_slot_in_full`; тесты
  ADR-0267 и ADR-0244 переписаны на слот.
- **(c) Что:** ось `GpuResourceGeneration` удаляется (§6), раз пересборка у контекста; остановка
  ограничена по времени (`DETACH_DEADLINE`) вместе с потоком растра; замер доли растра в кадре на
  сцене-сетке, записанный в теле PR, как вход для решения о потоке растра по ADR-0305 §10.
- **Ворота:** пункт ADR-0305 в `docs/gaps.md` сведён к строкам «поток растра на платформе X ждёт
  прогона».
- **Зависит:** (a), (b) от RS15a и RS15c; (c) от RS16. **Размер:** L.

## Дорожка E: работа движка, слитая мимо дорожек

Четыре PR изменили `flui-painting` и `flui-engine`, а один из них добавил ADR-0413 и ADR-0414,
пока у ADR-0304, ADR-0305 и ADR-0306 есть пункты в `docs/gaps.md`. Правило `AGENTS.md` («Build what
is accepted before designing further») остаётся: эти работы вписаны сюда задачами, и их долг
стоит здесь же. Изменение этих крейтов вне задачи спеки добавляет свою задачу в эту дорожку тем
же PR.

### RS20. Тёплый кадр без аллокаций, Early-Z, сжатые инстансы (#3493)

- **Слито:** `DrawOp` ≤ 64 Б и `RecordedOp` ≤ 72 Б (`const`-проверки в
  `crates/flui-painting/src/display_list/mod.rs`, размер операции ADR-0306 §5); `ClipTable` на
  сегмент (инстансы ядра UI в 2–2,25 раза меньше); одно кольцо uniform с выравниванием 256 Б;
  проход Early-Z с инстансами 32–52 Б; закэшированные sampler и layout у фильтров; offscreen
  `OpacityLayer` и `AdvancedShape` по `bounds ∩ attachment`.
- **Остаток:** нет.

### RS21. Модули и публичный API движка по Rust API Guidelines (#3494, #3504, #3507)

- **Слито:** публичные модули `device`, `executor`, `surface`, `prelude`; корень крейта сужен
  с 43 типов; `raster_executor` → `executor`, `offscreen` → `blit`. #3504 переписал документы,
  пути тестов и фильтры nextest на новые имена, #3507 привёл имена крейтов рендера к `try_new`,
  C-GETTER, C-CASE и ADR-0325.
- **Остаток:** нет; `git grep` по `SendReceipt`, `RasterVerdict`, `render_lent` и
  `raster_executor/` вне `docs/plans` пуст.

### RS22. `RenderGraph`, растеризатор на skrifa, 3D-сцена (#3496, ADR-0413, ADR-0414)

- **Слито:** декларативный `RenderGraph` с расписанием проходов и 3D-композиция сцены
  (ADR-0414), растеризация глифов на `skrifa` и `zeno` без `swash` (ADR-0413), `FragmentProgram`,
  KTX2, Dual Kawase; запись тёплого кадра без аллокаций
  (`warm_frame_allocations::warm_rect_gradient_text_record_allocates_nothing`).
- **Остаток (задача):** ADR-0413 добавил ещё одну частичную замену ADR-0092: свести цепочку в
  одну запись (`AGENTS.md`, «ADR Policy»). Производственный вызов `scene3d` (`Canvas::draw_scene3d`
  и `draw_card_scene3d` зовут только тесты и бенчи) записан пунктом `docs/gaps.md` «No widget
  draws a 3D scene»; переименование `Unit` → `CoordinateSpace` дошло до `docs/extending.md` и
  ADR-0098.

### RS23. Бикубическая выборка, внутренние тени, RSuperellipse, SDF-линии (#3498)

- **Слито:** `ImageSampling::Cubic` (Mitchell-Netravali, Catmull-Rom, B-сплайн) в пределах 2 LSB
  от CPU-оракула, аналитическая `BoxShadow { inset: true }`, `RSuperellipse`, SDF-линии; цели и
  тесты в теле PR.
- **Остаток:** нет.

## Состояние

| Задача | PR | Состояние | Доказательство |
|---|---|---|---|
| RS1 | #2384 | готова | `painting_it recording_contract::a_non_finite_op_is_refused_by_kind`, `…a_destructor_that_panics_during_reset_leaves_the_canvas_empty` (падает без порядка `reset`); `a_non_finite_op_is_omitted_and_the_frame_draws`, `inline_picture_replay_owns_its_root_clips` на lavapipe; `.snap` не тронуты; `rg draw_picture crates packages` пуст |
| RS3 | #2383 | готова | `layer_it region_contract` (четыре строки), `union_table`, `bounds_round_outward_with_aa_margin`; `tests::damage_readback` на lavapipe без правки ожиданий; `_ =>` над `DamageRegion`, `FullReason`, `ResyncReason` нет |
| RS5 | #2392 | готова | `layer_it scene_apply_contract` (десять строк), `content_version_contract` (две), `scene_table_cost` (четыре): копий 4 / 5 / 5 / 6 на 100 / 1 100 / 30 000 / 100 000 узлах при одних слотах, k = 8 операций в одном листе копируют 2 / 3 / 3 / 4 узла; `scene::table::tests` (модель против `BTreeMap`, `Arc::ptr_eq`, рост 1 024 → 1 025 создаёт 3 узла и 0 копий); `Publish` корня с теми же слотами копирует 3 узла при 40 и при 1 000 детях (до разности слотов 3 и 33); новая граница над 10 и 100 узлами даёт 11 и 101 `depth_updates`; `xtask globals` со строкой `scene::id::NEXT_LINEAGE`, `send-impls` без строк |
| RS14 | #2382 | готова; `RasterExecutor` переходит в RS15 вместе с командами, его единственный API это ход по ним | `every_slot_shares_one_device_one_glyph_atlas_and_one_pipeline_per_format` (lavapipe): 3 слота в двух форматах дают 1 instance, 1 device, 1 атлас, 2 набора пайплайнов, 0 сборок на перерисовке; до: 3/3/3/3 |
| RS6 | #2399 | готова | `layer_it scene_patch_damage` (девятнадцать строк, каждая падает без своей части: следа `Place` с размещением корня, сравнения эффектов, разрешения последователей, выбора присоединённого лидера, глубины цепочки последователей, цепочек до общего предка (12 вложенных последователей: 24 разрешения вместо 531 440), спаривания последователей за один проход (2 000 соседей: 4 001 чтение ссылок вместо 8 006 001), бахромы билинейной выборки лупы, ветви лидера под `LeaderClip::Hide` и последователя, чья цепочка идёт через скрытого, цепочки из 30 000 эффектов на стеке в 256 КиБ, клипа над сжатым фильтром в той же границе и в дочерней, ленивого чтения входов фильтров (50 размытий над 200 кусками: при далёком сдвиге 100 чтений, только записи фильтров, а не 500 с кусками; при правке под ними 600), ядра фильтра под сжимающим предком, суммы ядер вдоль цепочки (три фильтра и лупа между ними; с максимумом вместо суммы строка падает), `damage_extent` картинки, замыкания над подложкой); `patch_damage_covers_diff_damage`: 10 000 случаев по три патча (метки, сдвиги, эффекты, добавление и удаление кусков, перестановки, сдвиг лидера) зелёные за 0,7 с, подсаженный патч без следа одной операции пойман; `the_renderer_kernel_stays_inside_read_closure` (flui-engine); `damage_readback_tests` на lavapipe без правки ожиданий; в тестах differ четыре ожидания следуют правилу §6 (подложка берёт и то, что читает, цветовой фильтр без границы даёт `Full(Unbounded)`); счётчики `followers_resolved`, `follower_pairing_reads`, `filter_input_reads`, `depth_updates`; у differ нет своих `backdrops` и `foreground`, у `frame_protocol.rs` нет своего радиуса: оба зовут `read_closure` и `close_over` |
| RS7 | #2401 | готова | `layer_it pending_log_contract`: пять строк ADR (`a_full_log_folds_its_two_oldest_entries`, `damage_from_an_older_base_covers_the_newer_one`, `a_base_from_another_lineage_renders_full`, `a_lost_completion_over_reports_and_never_under_reports`, `a_surface_change_in_the_log_publishes_full`) и пробы повторного входа `a_released_content_drops_after_the_owner_is_released`, `a_fold_releases_its_contents_after_the_owner_is_released` (40 кадров без подтверждения: журнал не больше 16 записей, свёрнутая запись сохраняет `Full(SurfaceChanged)`); каждая строка падает без своей проверки (линия, «только вперёд», сворачивание, отпускание после заимствования, сброс записей по подтверждению); счётчик `pending_log_folds`; `apply` (в `Applied::released`), `completed` и `renew` возвращают `ReleasedContents` для `Outbox` (ADR-0287), включая заменённую версию и содержимое, отпущенное сворачиванием; память журнала ограничена 16 записями |
| RS15a | #2396 | готова (ревью принято) | `engine_it` 17 тестов; без фикса падают `a_superseded_scene_is_dropped_after_the_inbox_lock_is_released` (взаимоблокировка), `a_full_settlement_ring_holds_the_next_frame`, `a_stopped_executor_settles_every_pending_frame_failed`, `a_failed_resize_is_held_in_the_record_and_retried_next_turn`, `a_panicking_subscriber_cannot_strand_a_refused_slot`, `an_untaken_panic_payload_is_dropped_outside_the_slot_table`, `a_refusal_whose_error_panics_when_formatted_still_commits`, `a_surface_loss_keeps_the_barrier_of_a_pending_resize` |
| RS15c1 | #2407 | готова | `a_surface_targets_display_equals_the_platforms_connection`: X11 под `Xvfb` (`x11_window`), Wayland под `weston` (`platform_it`), `the_headless_display_connection_answers_no_display`; проверка типов Windows, macOS, iOS, Android, wasm32 |
| RS15c2 | #2441 | готова (ревью принято) | `engine_it`: `window_slots::a_window_slot_attaches_unconfigured_and_its_first_size_configures_it`, `…a_frame_stamped_before_a_restore_is_refused_on_its_generation` (падает, если restore не поднимает поколение), `…a_windows_colour_and_latency_reach_the_backend_once_a_turn`, `…a_dropped_surface_is_asked_of_the_owner_and_a_restore_answers_it`, `…a_restore_keeps_the_barrier_of_a_refused_size`, `…a_restore_queued_before_a_surface_loss_does_not_rewind_the_generation`, `executor::a_size_the_backend_always_refuses_is_not_retried_and_warns_once` (падает и при повторе всякого отказа, и при warn на каждый ход), `a_surface_loss_keeps_the_barrier_of_a_refused_size`, `a_failed_resize_is_held_in_the_record_and_retried_next_turn` (строки Timeout и Panic); lib: `surface_factory::tests::a_surface_on_a_foreign_display_is_refused_before_wgpu_sees_it` (три чужих дисплея без сравнения доходят до wgpu), `gpu_context::tests::a_window_its_adapter_cannot_present_to_is_refused_at_attach`, `…a_failed_window_frame_keeps_the_shared_caches` (без фикса второй кадр строит второй атлас), `…a_lost_window_surface_is_left_for_its_owner_to_replace` (исполнитель не создаёт поверхность, владелец получает `SurfaceReplacementNeeded`), `…a_resize_whose_configure_panics_leaves_the_old_size`, `…a_latency_change_repaints_the_next_frame`; compile-fail `surface_factory_is_owner_local`, `surface_factory_rejects_borrowed_window`; поверхности окон без GPU с no-op бэкенда wgpu (`testing::noop_surface_factory`); присутствие на реальном окне проверяет RS16 |
| RS19a | #2445 | готова (ревью принято) | `gpu_context::tests::a_panic_in_one_slot_rebuilds_the_shared_caches_and_keeps_the_pipelines` (lavapipe; паника после записи кадра, до отправки; без сохранения библиотеки после паники наборов пайплайнов 3 вместо 1), `…a_torn_painter_whose_drop_panics_keeps_the_frames_panic` (без сдерживания сброса в записи слота паника сброса вместо паники кадра), `headless::…an_unwound_capture_leaves_the_next_capture_drawing` (наборы пайплайнов не растут), `executor::sender::tests::a_send_racing_the_stop_is_drained_or_handed_back` (без ожидания отправок остановка возвращается раньше отправки), `engine_it executor::a_command_sent_during_the_stop_comes_back_gone` |
| RS4 | #2416 | готова | `rendering_it paint_matrix::a_picture_run_holds_one_render_objects_output` (падает без запечатывания по владельцу); readback `composited_layer_update_readback` и lib flui-engine на lavapipe без правки; снимки paint не перегенерированы; perf: `layers_produced` без изменений во всех сценариях, `slide_transition_tick.layers_reused` 1 → 30 (30 строк панели теперь 30 картинок, а не одна); общие ворота с RS8 на голове производителя: см. строку RS8 |
| RS8 | #2416 (#2427) | готова; update выше 1,6× принят автором спеки, остаток переходит в RS8c | `rendering_it`: `a_clean_boundary_emits_no_operation`, `a_paint_panic_applies_no_patch_and_keeps_the_presented_version`, `a_boundary_holding_a_leader_is_retained`, `a_boundary_painted_alone_reads_the_anchor_its_parent_gave_it`, `retained_frames_match_a_full_repaint_over_random_trees_and_marks` (сравнивает `flatten()`); `flui-runtime`: `a_refused_submit_keeps_its_damage_owed`, `a_refused_patch_rebuilds_under_a_new_lineage`, `a_hot_reload_renews_every_scene_lineage` (две презентации; падает без `renew_scene`); `flui-app`: `a_base_mismatch_renders_full`; `layer_it scene_table_cost::entries_sharing_a_bucket_copy_it_once` (64 записи на одну текстуру и одну ссылку копируют столько же узлов таблицы, сколько одна); readback на lavapipe без правки ожиданий, снимки не перегенерированы. Ворота `paint/rotated_box_turn_change/inline`, одна машина, одинаковая работа кадра: голова = paint + `apply`, main = paint + graft + `LayerDiffer::diff` того же кадра (локальный bench `rotated_box_turn_change_with_diff` на main, не в репозитории). update при N = 1 / 1 000 / 10 000, один прогон criterion (голова, main с differ, снова голова): голова 3.34–3.67 / 5.65 / 19.8–22.6 µs, main с differ 2.02 / 3.51 / 15.4 µs; callgrind update на голове 17.6k / 17.6k / 17.7k Ir (плоско по N; было 21.1k до ссылок без копий матриц, листьев по 8 и узкого unshare). Эквивалентность путей damage: `layer_it scene_effect_update` прогоняет таблицу с общим и с принудительно раздельным путём и сравнивает damage и `flatten()`. Исправления по ревью Codex: `a_replaced_version_drops_outside_the_pipeline_borrow`, `a_pixel_ratio_change_retires_the_nodes_it_replaces`, `a_renewed_owner_numbers_its_scenes_apart`, `a_boundary_under_a_moved_clean_boundary_reads_the_moved_anchor`. repaint при N = 1 000: голова 628 µs, main 541 µs, main с differ 591 µs (≤ 1.5× main). perf baseline: `label_change` 462 (было 502), `list scroll` 4 296 (4 300), `slide_transition_tick` 65 (78), `full_reassemble` 2 873 (2 880) аллокаций; `caret_blink_in_10k_list`: `nodes_painted` и `scene_ops` равны на 1 000 и 10 000; `slide_transition_tick`: `scene_depth_updates` 0, `damage_full` 0 |
| RS8c | #2447, #2448, #2456, #2511, #2533, #2545, #2688 | закрыта: общий буфер `FragmentOp` на проход (#2447: метка 366 → 298 аллокаций, прокрутка 3 551 → 3 413, перестройка 1 837 → 1 699, рабочие счётчики равны); порядок детей ставится в очередь прохода только для непростого порядка (#2448: кнопка 5 055 → 4 966 живых байт, `boundary_contents::a_parent_painting_its_child_again_drops_the_order_that_left_it_out`); прогон, который только рисует, вклеивается без `Save`/`Restore`, первый прогон оборачивается в своём буфере, пул красок канваса встроен (#2456: repaint `paint/rotated_box_turn_change/inline` при N = 1 000 750 → 620 µs, при 10 000 9.02 → 6.93 ms, update 5.85 → 4.75 µs в одном прогоне criterion; аллокаций repaint при N = 1 000 6 050 → 4 050; `recording::isolated_append_scopes_only_a_run_that_changes_replay_state`); один рекордер и один канвас на проход живут между кадрами, канвас отдаёт запись через `Canvas::take_recording` и держит до четырёх красок без шейдера, слои эффектов узла собираются в буфер прохода, `Matrix4::transform_rect` без деления для аффинной матрицы (repaint при N = 1 000 630 → 504 µs, при 10 000 10.68 → 8.27 ms в одном прогоне criterion с main; callgrind repaint при N = 1 000 4.72M → 3.70M Ir, update 18.3k Ir без изменений; аллокаций: прокрутка 3 060 → 3 018, перестройка 1 388 → 1 346, каретка 60 → 58; `recording::a_taken_recording_shares_its_plain_paints_with_the_next`); освобождённые версии, узлы таблицы и содержимое обновления слоёв возвращаются владельцу сцены (`ReleasedContents::reclaim`, `SceneOwner::restock`): заменённая версия ждёт, пока её не отпустит растр и конвейер, запись копирует общий узел таблицы в пустой запасной, обновление слоёв пишет через `SceneWriter::with_effects` в возвращённое содержимое (`slide_transition_tick` 21 → 17 аллокаций, все 17 в семантике, в paint и сборке сцены ни одной; метка 270 → 262, каретка 58 → 51; `layer_it scene_reclaim`: `reclaimed_buffers_never_change_a_version_someone_holds`, `an_update_writes_into_what_the_owner_reclaimed`; callgrind update при N = 1 / 1 000 / 10 000 после 20 показанных кадров 17.6k / 17.7k / 17.7k Ir без единой аллокации против 16.7k Ir с четырьмя на голове предыдущего шага: возврат и разбор запасов стоят около 1k Ir, это плата за кадр без кучи); чанки перерисовки, которые отпустила завершённая версия, возвращаются владельцу сцены, и следующий прогон пишется в чанк и `Arc` возвращённого (`SceneWriter::chunk`), а его опустошённый список команд уходит канвасу (`Canvas::record_into`): callgrind repaint при N = 1 000 после 20 показанных кадров 4.41M → 3.09M Ir, вызовов `malloc` за 21 кадр 68 071 → 8 321, примерно одна аллокация на лист вместо трёх; аллокаций: метка 262 → 251, каретка 51 → 44, прокрутка 3 019 → 3 023 и перестройка 1 349 → 1 354 (рост пула запасных чанков в первых кадрах); `layer_it scene_reclaim::a_repaint_records_into_the_chunks_the_owner_reclaimed`, `recording::a_canvas_records_into_a_buffer_it_was_handed`; обновление слоёв ставит в патч только содержимое и место границы (`Refreshed::Patched`) вместо копии `BoundaryRecord`, цепочка узлов читает запись каждого узла один раз (callgrind update после 20 показанных кадров при N = 1 / 1 000 / 10 000: 18.0k / 18.1k / 18.1k → 17.1k / 17.1k / 17.1k Ir, 0 аллокаций; criterion на одной машине: main 3.82 / 5.64 / 15.7 µs, голова 3.53 / 5.25 / 12.2 µs; `xtask perf --check` даёт те же находки, что на main). Закрыта с разрывом: repaint 504 µs против 630 µs main той же машины (0.80×; цель 478 µs при main 541 µs, это 0.88×) взят, а update 2.13 / 3.08 / 12.7 µs не взят: они просят около −40 % Ir, а профиль размазан. Самые крупные доли: `memcpy` 14 % (переносы версии, слоёв и записей во многих местах, ни одно больше 1 %), поиск в таблице узлов около 1k Ir, сброс буферов прохода в `paint_in_phase` 1.4k, остальные строки не больше 2 %. Разрыв это постоянная цена удержанной модели (принята автором спеки 2026-11-11); дальше по линии идёт вариант C ADR-0333 | update на голове RS8 в одном прогоне с main с differ: 3.34–3.67 против 2.02 µs, 5.65 против 3.51 µs, 19.8–22.6 против 15.4 µs; разбивка callgrind на update при N = 1 000: `apply` 10.6k Ir (`patch_damage` 8.0k: замыкание `effects_damage` 1.9k, `Scope::through` 1.6k, `mapped` 1.5k, `Geometry::fold` 1.2k, `node_links` 0.9k), `run_paint` 5.6k (`refresh_boundary` 2.9k, `scene_applied` 1.2k), `memcpy` 2.3k, в основном переносы `BoundaryRecord`. repaint при N = 1 000 на голове 504 µs против 630 µs main той же машины (цель 478 µs мерилась на машине, где main давал 541 µs); разбивка callgrind 3.70M Ir до пула чанков: `malloc` 16 % (три аллокации на лист: команды канваса, `Arc<DisplayList>` и `Arc<Chunk>`; пул чанков снял их на повторных кадрах), `memcpy` 16 % (переносы `DrawCommand` в `DisplayList::record`, `Chunk::new`, `seal_picture`), `paint_subtree_impl` 14 %, `Matrix4::transform_rect` 5 %. Известная цена с RS8: ошибка семантики после paint отбрасывает патч, и повтор кадра перерисовывает корневую границу целиком, а не только границы, которые кадр был должен |
| RS19b | #2477 | готова | `engine_it executor`: `a_device_rebuild_refuses_the_frames_stamped_before_it_and_redraws_in_full` и `…a_failed_rebuild_is_reported_and_the_next_waits_out_its_backoff` (без перештамповки после пересборки кадр до неё рисуется), `…a_device_rebuild_keeps_the_barrier_of_a_refused_size` (без барьера размера кадр под отклонённый размер рисуется), `…a_given_up_rebuild_holds_until_the_owner_sends_a_probed_device`, `…a_rebuild_that_panics_with_its_device_in_place_restamps_every_slot` (без перештамповки кадр до потери рисуется), `…a_loss_met_by_a_frame_is_published_with_its_rebuild_due_now` (без публикации после обхода слотов здоровье остаётся `Healthy`), `…a_backend_that_cannot_request_devices_gives_up_at_once`, `…an_offscreen_slot_the_rebuilt_device_refuses_holds_why_and_asks_no_surface` (с запросом поверхности для любого слота падает), `…a_slow_failed_rebuild_waits_its_backoff_from_when_it_ended` (без повторного чтения часов ожидание 0 вместо 16 мс), `…a_panicking_clock_still_publishes_a_loss_and_wakes_the_owner` (без защиты чтения часов в `note_loss` потеря не публикуется), `window_slots::a_window_the_rebuilt_device_cannot_present_to_asks_for_a_new_surface`, `…a_window_over_the_rebuilt_device_limit_waits_for_a_size_that_fits` (с запросом поверхности для любого отказа окна падает), `…a_rebuild_refusal_is_committed_before_the_clock_is_read_again` (с чтением часов сразу после попытки отказ теряется); `gpu_context::tests::a_refusal_outlives_the_attempt_that_found_it` (без переноса отказов между попытками отказ теряется); `device_health::tests::the_rebuild_backoff_climbs_to_its_ceiling_and_gives_up_after_ten_at_it` (без ожидания отсрочки тест отсрочки падает); `gpu_context::tests::a_device_rebuild_keeps_the_surfaces_and_redraws_every_slot_in_full` (lavapipe; без сброса художника кадры на новом устройстве остаются `DeviceLost`). Окна на новом устройстве без GPU не проверены: lavapipe без окна, у no-op адаптера нет поверхности |
| RS9 | #2504, #2525 | готова; слои читаются из версии на месте, `flatten` за `testing`; счётчик обхода движка уходит в RS12 вместе со счётчиками записи | `flui-layer`: `layer_it::scene_links::a_version_resolves_links_and_annotations_as_its_flattened_tree_does` (5 000 случайных версий: снимок слоёв версии читает те же виды в том же порядке, что плоское дерево), `layer_it::inspect::*` (поля слоёв через версию); `flui-testing`: `inspect::a_layer_id_names_its_boundary_while_it_stays` (кадр без изменений сохраняет все id, корень переживает перерисовку; id другого поколения, другой линии и записи за концом – `gone`; падает, если не сверять линию); `flui-widgets` perf: `perf_an_idle_frame_leaves_the_retained_scene_alone` (G3 через `HeadlessHost` и `UiRuntime::pump`: 100 запрошенных кадров не публикуют версию и ничего не отправляют, ни одной аллокации за 100 кадров простоя; базовая линия `xtask perf` держит 0); `rg 'flatten\(' crates --glob '!**/tests/**'` находит только определение за `testing`; `flui-engine` lib: `layer_walk::tests::a_version_walks_as_its_flattened_tree` (2 000 случайных версий с эффектами, лидерами и последователями: тот же порядок, те же слои, куски и размещения, последователи с тем же преобразованием до 1e-6), `…a_partial_walk_enters_only_the_boundaries_its_damage_reaches` (ряд из 10 и из 100 границ: частичный обход входит в 3 узла в обоих; падает, если отсечение снять), `tests::version_readback::a_partial_frame_of_a_version_draws_as_its_flattened_tree` (lavapipe: частичный кадр версии пиксель в пиксель с плоским деревом, страж вне damage цел; падает, если отсекать все слоты), `…a_raster_panic_renders_the_next_frame_in_full`, `…a_boundary_in_the_last_partly_damaged_pixel_draws_its_share` (damage кончается внутри пикселя: граница в нём рисует свою долю; падает при отсечении по сырому damage), `…a_clipped_destination_reading_chunk_redraws_inside_its_clip` (multiply под клипом: кадр как у плоского дерева, следующий кадр частичный; падает, если проверять straddle и для версии), `layer_walk::tests::a_culled_walk_enters_every_chunk_its_damage_meets` (2 000 случайных версий и damage: каждый кусок, который плоское дерево сажает в damage, обход посещает; оракул не читает `Geometry`; падает без размещения в цепочке), `…a_culled_walk_enters_a_slot_whose_blur_reaches_the_damage` (падает без ядра фильтра), `layer_it::a_cull_asked_in_walk_order_answers_as_one_asked_alone`, `engine_it::retained_version::a_retained_version_renders_as_its_flattened_tree` (публичный `HeadlessRenderer::render_scene`; падает, если обход версии не рисует куски); `engine_it`, `layer_it`, `app_it`, `flui-runtime` зелёные; `engine_it executor::latest_frame_wins_and_superseded_damage_folds_into_the_survivor`, `tests::damage_readback::a_moved_box_repaints_its_old_and_new_positions_only` на месте |
| RS16 | #2549, (PR B) | готова: внешние текстуры принадлежат слоту `GpuContext` и едут в `SceneSnapshot` (#2549); Win32, AppKit, Wayland и X11 рисуют каждое окно слотом одного inline-исполнителя (`runner/raster_host.rs`), у окна нет своего `Renderer`, хук пре-презента и `install_pre_present_hook` удалены, контекст уходит вместе с владельцем цикла; ворота `rg 'Arc<Mutex<RasterLane>>\|with_backend' crates` пусты после RS17; скрытый слот покрыт тестом исполнителя: `NotShown` отвечается до рендера, текстура поверхности не берётся | `engine_it executor::a_frames_texture_updates_apply_before_it_whether_shown_or_superseded` (падает, если вытесненный кадр теряет обновления); `gpu_context::tests::each_slot_draws_its_own_textures_under_the_same_id_across_a_rebuild` (lavapipe: два слота с id 1 рисуют красный и синий, после пересборки устройства образы возвращаются, `detach` их сбрасывает; падает при общем реестре и без повторной загрузки); `layer_it texture_registry::merged_updates_keep_the_newest_frame_and_every_retirement`; `app_it runner_close::two_windows_draw_on_one_device` (G5 через оконный путь: потеря устройства роняет кадры обоих окон, одна пересборка возвращает оба; падает на устройстве на окно); `app_it native_linux` (окно Wayland и X11 рисует первый кадр слотом на программном GPU; падало abort'ом, пока контекст уходил в TLS-деструкторе потока); `engine_it executor::a_slot_that_is_not_shown_settles_not_shown_and_redraws_in_full_when_shown`; `app_it runner_frame_ordering` (один `RasterCommand::Frame`, два `RasterLane::new`, два `pump_with_device_recovery`); `runner_close` R21 и R22 зелёные |
| RS17 | #2578 | готова; Android и iOS не запускались на устройстве со слотами, строки `platform-parity.toml` не подняты | Android и iOS рисуют каждое окно слотом того же inline-исполнителя через общий `RasterSlot::{show, pump}`; `RasterLane`, `device_recovery.rs`, `surface_lifecycle.rs`, `retry_backoff.rs` удалены, `DirectSink` остался вебу (`direct_sink.rs`); `rg 'Arc<Mutex<RasterLane>>\|with_backend' crates` находит только `raster_owner.rs` (удаляется следующим PR); кросс-проверка типов `aarch64-linux-android` и `aarch64-apple-ios` | `engine_it window_slots`: строки освобождения поверхности владельцем (`a release`, `a release, then a restore`, `a restore taken before a release sent after it`, `a released window the rebuilt device cannot present to`), `a_lent_scene_draws_once_and_the_next_frame_draws_in_full` (падает без долга полной перерисовки), `a_lent_render_commits_what_it_did_to_the_surface`; `every_transition_of_the_table` (38 строк); `flui-app` `raster_host::tests`: `a_released_surface_waits_for_the_platform_and_comes_back_when_it_does`, `a_window_with_no_native_surface_waits_for_the_platform`, `a_refused_surface_is_asked_again_at_its_pace`, `a_window_given_back_adopts_a_probed_device_before_its_surface` (каждый падает без своей части), `a_lent_scene_draws_and_the_next_frame_draws_in_full`, `raster_host_damage_matrix` (перенесённые из `raster_lane` строки damage); `app_it runner_frame_ordering` (три `RasterSlot`, три `self.raster.pump(`, один `RasterCommand::Frame`) |
| Удаление `RasterOwner` | #2593 | готова | `raster_owner.rs` и типы `RasterHandle`, `RasterAck`, `RasterCompletion`, `RasterSubmitError`, `PumpOutcome`, `FrameDropReason`, `SurfaceState`, `InFlightTicket` удалены; каждая поверхность рисует слотом inline-исполнителя; протокол покрыт `engine_it executor` (`latest_frame_wins_and_superseded_damage_folds_into_the_survivor`, `every_render_outcome_settles_its_frame`, `a_stopped_executor_settles_every_pending_frame_failed`); clippy Linux и wasm32, тесты `flui-engine`, rustdoc, `cargo xtask checks` |
| RS2 | #2619, #2673 | готова: команда это приватный `TransformId` и `DrawOp` (`RecordedOp`), таблица трансформов списка `SmallVec<[Matrix4; 1]>`, читатель отдаёт `DrawCommand<'_> { transform: &Matrix4, op: &DrawOp }` и разрешает `PayloadId<T>` через `payload`; крупные данные (`Path`, `NestedRRects`, `ImageRegionPlacement`, `ColorFilter`) в буфере payload'ов списка (ADR-0333); `DrawOp` ≤ 112 Б, команда ≤ 120 Б под `const`-проверками; движок ставит CTM один раз на запись и сравнивает адрес записи раньше значения (§5) | `recording_contract::ops_under_one_transform_share_its_entry`, `…appended_commands_keep_their_transforms`, `…re_recording_a_warm_list_with_payloads_allocates_nothing` (0 аллокаций; падает, если `clear` отпускает буфер), `…appended_payloads_follow_their_commands` (падает без переиндексации в `append` и без общей записи тени и заливки); `cargo xtask perf --check` поверх main aa45efa8d: `list_10k_scroll_one_screen` 907 232 → 893 840 Б, `full_reassemble` 361 757 → 344 901 Б, `label_change` 21 776 → 21 360 Б, `caret_blink` 5 860 → 5 052 Б; строки контролов: bytes −3…−12 %, холодное монтирование +1 аллокация на буфер у checkbox, switch, elevated_button и +2 у chip, filter_chip (принято координатором; прогретая перезапись 0); `commands_under_one_entry_reuse_the_installed_transform_by_address` (три рисования под одной записью и одно под другой: одно сравнение по значению, без адресной проверки три) |
| RS18 | #2601 | готова; в браузере не запускалась | веб ждёт `GpuContext::bootstrap` в `spawn_local` и подключает слот холста (`RasterHost::attach_bootstrapped`); потеря устройства или WebGL-контекста снимает исполнитель со слотом до запроса нового контекста; `DirectSink`, `direct_sink.rs`, старый `RasterBackend`, `PrePresentHook` и `FrameLiveness::publish` удалены, `SlotBackend` переименован в `RasterBackend`; `app_it runner_frame_ordering::frame_sites_drive_the_raster_executor` (четыре `RasterSlot`, четыре `self.raster.pump(`, один `RasterCommand::Frame`); `raster_host::tests::every_settled_verdict_maps_to_its_submit_verdict` (вместо таблицы `DirectSink`); `cargo xtask wasm-check`, clippy wasm32 |
| RS19c | #2615, #2618 | ось удалена; поток растра в движке (`RasterExecutor::spawn`, `DETACH_DEADLINE`); размещение в flui-app есть (#2678, #2691, #2707); на Wayland поток растра по умолчанию в любой сборке, `desktop_placement`; X11 inline до прогона на настоящем X-сервере, Windows и macOS inline до прогона на устройстве; прогон двух окон (одно закрыто) на lavapipe в Confirmation ADR-0305; замер доли растра на сцене-сетке: `crates/flui-app/benches/raster_share.rs`, таблица в теле его PR | `GpuResourceGeneration`, `FrameStamp::gpu_resource_generation` и фикстура `gpu_resource_generation_private_field` удалены, `FrameStamp::new` берёт три значения; кадр до пересборки отклоняется по поколению слота (`executor::a_device_rebuild_refuses_the_frames_stamped_before_it_and_redraws_in_full`, зелёный без оси); clippy и тесты flui-foundation, flui-engine, flui-app |
| RS15b | #2625, #2628 | эпоха кадра выпускается рантаймом; `Queued`, `FrameSettlement`, `UiRuntime::settle_frame` и запись `PendingFrame` | `a_queued_frame_settles_by_its_stamp_and_a_stale_settlement_is_ignored`, `each_submitted_frame_takes_the_next_epoch_of_its_runtime`, `a_settlement_commits_the_revision_its_frame_was_painted_from`, `a_later_settlement_folds_the_frames_it_superseded`; clippy и тесты flui-runtime, flui-interaction, flui-testing |
| RS11 | #2699 | построена: частичный кадр перерисовывает регион проходом на прямоугольник или одним проходом под рамкой региона, что дешевле по предсказанию (`FramePlan::RetainedPartial(Region)`, `Renderer::record_frame_content`, `crates/flui-engine/src/frame/region_cost.rs`): после каждого круга замыкания (не больше `Region::MAX`) обход версии, отсечённый рамкой, считает для каждого куска его команды и число прямоугольников, которые встречают его границы, `m`; по прямоугольникам – `Σ команд·m + PIXEL_COST·Σ площади + PASS_COST·прямоугольников`, рамкой – `Σ команд + PIXEL_COST·площадь рамки + PASS_COST`; при равенстве – прямоугольники; обход пропускается, когда `PIXEL_COST·(площадь рамки − Σ площади) − PASS_COST·(прямоугольников − 1) ≥ (прямоугольников − 1)·C`, где `C` – все команды версии, сложенные без отсечения раз на версию из числа каждой границы, которое её содержимое берёт при сборке (`BoundaryContent::commands`); эффект стоит только командами под ним (снимок фона, слой сохранения, группа прозрачности за проход не взвешены); взятая рамка замыкается снова, и замыкание, не сошедшееся за `Region::MAX` кругов, даёт полный кадр. `PIXEL_COST = 0,15` и `PASS_COST = 500` (в командах) подобраны на lavapipe так, чтобы каждый замеренный случай выбирал быстрый план; без `PASS_COST` восемь ячеек вплотную при N = 60 выбирают прямоугольники. Выбор против лучшего (растр с правилом; лучший замер): RS11, 2 прямоугольника – прямоугольники, 17,8 мс (прямоугольники); 8 малых – рамка, 19,2 мс (рамка); 8 по 100×100 – рамка, 33,3 мс (рамка); 8 по 100×100 без большого куска – прямоугольники, 1,62 мс (прямоугольники); `raster_share`, две дальние ячейки при N = 10/30/60 – прямоугольники, 3,5/3,6/5,2 мс (прямоугольники); восемь ячеек – прямоугольники (прямоугольники); восемь вплотную при N = 10 – прямоугольники, 4,58 мс (прямоугольники), при N = 30 и 60 – рамка, 4,97 и 5,16 мс (рамка). Обход выбора стоит около 0,9 мс за кадр при N = 60 (рамка двух дальних ячеек достаёт около 7 000 кусков), 65–70 мкс при N = 10, 7–13 мкс в сцене RS11, и ничего при одном прямоугольнике; две дальние ячейки над сеткой 60 × 60 из `region_cost::tests` (release, C = 7 200): обход 150 мкс, проверка границы 6 нс а сумма команд версии читает одно число на границу, не куски, так что дальние ячейки обходом больше не платят. Веса – гипотезы lavapipe; прогон на одном настольном и одном тайловом мобильном GPU должен строка `partial-frames-redrawn-by-their-damage-region` в `crates/flui-native/platform-parity.toml`. Вставка соприкасающихся прямоугольников с общей целой стороной сливает их (`Region::insert`). Замер `raster_share` (`crates/flui-app/benches/raster_share.rs`, X11 под Xvfb, lavapipe, 1200², медианы 30 кадров, N = 60): две ячейки в противоположных углах – рамкой 95,3 % поверхности, 4 записанных куска и 7 076 вставок из кэша, растр 90,1 мс (CPU 14,1 мс), по прямоугольникам 0,12 %, 4 куска и 21 вставка, 4,2 мс (CPU 1,3 мс); восемь ячеек – 95,6 %, 16 и 7 064, 89,4 мс (CPU 14,3 мс) против 0,50 %, 16 и 86, 5,9 мс (CPU 2,5 мс). Плохие случаи прохода на прямоугольник, до правила: сцена RS11 – lavapipe, 512², корневой кусок из 20 000 прямоугольников 4×4 под восемью границами, медианы 27 кадров, кэш записей включён – на прямоугольник 17,7 мс при 2 прямоугольниках и 81,4 мс при 8 (8 проходов, 8 вставок большого куска), рамкой 24,7 и 25,0 мс, полный кадр 33–38 мс; с восемью квадратами 100×100 над тем же куском – 92,0 мс против 33,5 мс; без большого куска – 1,6 против 2,1 мс. `raster_share`, восемь ячеек вплотную через одну (две строки через одну): N = 10 – 4,8 мс на прямоугольник против 6,4 мс рамкой (8,3 % поверхности против 21,2 %), N = 30 – 4,8 против 4,7 мс (1,73 % против 2,66 %), N = 60 – 5,3 против 4,6 мс (0,50 % против 0,71 %). Запись куска один раз со вставкой в следующие проходы не построена: на тех же кадрах с ней записано столько же кусков (4 и 16, ни один не записан в двух проходах), растр 4,1 и 6,1 мс, в пределах шума (`docs/gaps.md`). G2 держит тест движка `tests::version_readback::region_frames_match_a_full_frame` (design.md, «Счётчики»): две ячейки в противоположных углах дают регион из 2 прямоугольников (`damage_rects = 2`) и `region_passes = 2`; падает, если планировать рамку | трекер держит `Region`; замыкание над читателями фона идёт по прямоугольникам: все члены группы фоновых фильтров лежат в одном прямоугольнике региона, и группа снимает фон там же, где полный кадр; читатель в промежутке между прямоугольниками остаётся, как его нарисовал прошлый кадр; фигура, читающая цель поперёк прямоугольника, перерисовывается целиком, потому что damage замкнут над её куском; слот окна (и веб) применяет регион по прямоугольникам. Readback (lavapipe): `tests::version_readback::region_frames_match_a_full_frame` (по прямоугольникам: равен полному кадру, `region_passes = 2`, вне прямоугольников пиксели не изменились; с одним scissor вокруг обоих и отсечением по прямоугольнику 14 628 пикселей отличаются; падает, если планировать рамку); `tests::version_readback::a_heavy_chunk_redraws_a_region_under_its_bounding_box` (два прямоугольника над корневым куском из 20 000 квадратов – один проход под рамкой, замкнутой над фильтром под ней, пиксели как у полного кадра, вне прохода байты как до кадра; падает с планом «всегда прямоугольники»); `region_cost::tests::a_region_is_redrawn_the_way_predicted_cheaper` (восемь малых над большим куском – один проход, восемь над сеткой малых – восемь, два дальних над сеткой 60 × 60 – два; падает с правилом, заменённым на «всегда прямоугольники» или «всегда рамка»; граница пропускает обход у всех, кроме восьми над большим куском, и только там, где обход тоже выбрал бы прямоугольники); `layer_it region_contract::rects_that_share_a_side_merge`; `tests::damage_readback::a_backdrop_reader_in_the_gap_between_a_regions_rects_is_left_alone` и `tests::version_readback::a_backdrop_effect_in_the_gap_between_a_regions_rects_is_left_alone` (два прохода, замыкание ничего не добавляет, пиксели как у полного кадра, вне прямоугольников байты как до кадра; падают, если планировать рамку); `tests::damage_readback::a_backdrop_group_takes_one_rect_of_a_region_frame` и обе `a_backdrop_group_outside_the_damage_still_captures_at_its_first_member` (без прямоугольника над группой в замыкании первый член не перерисовывается и 256 пикселей устаревают; строки с дальним прямоугольником падают, если планировать рамку); `tests::damage_readback::a_destination_reading_shape_across_a_region_pass_is_redrawn_whole` (кадр совпадает с полным, следующий остаётся частичным: damage замкнут над куском, читающим цель). `damage::tests::plan_frame_table` (регион из любого числа прямоугольников – проход на каждый); `layer_it region_contract::an_enclosing_rect_takes_its_whole_pixels_without_a_margin`. `cargo xtask perf --check` держит baseline без правок |
| RS12 | | готова: счётчики `RasterCounters` и кэш записей кусков (`recording_cache.rs`: `RecordingKey { content, raster, ambient, epoch }`, в `RasterKey` линейная часть и дробная часть переноса, в `AmbientKey` непрозрачность и размер цели; scissor, SDF-клип и цепочку клипов входа применяет вставка (ADR-0306 §2); целые пиксели переноса – `PixelOrigin` записи, и кусок, сдвинутый на целые пиксели, попадает, пока дробная часть переноса сохраняет биты (перенос на двоичной сетке, целые или четверти пикселя; недвоичная дробь за степенью двойки округляется иначе, и такой сдвиг пишется заново; дробь в ключе меньше 1 и для переноса чуть ниже 0): вставка сдвигает каждую позицию устройства, которую держит запись (`pixel_shift.rs`, по исчерпывающей деструктуризации на тип экземпляра и для вершин тесселяции); кусок, захватываемый для кэша, пишет все свои глифы без отсечения по scissor входа, а вставка оставляет вне scissor входа те же глифы, что запись на месте (одно правило `batches::outside_scissor`), поэтому кусок, сдвинутый под неподвижным режущим клипом, и кусок под двумя клипами попадают одной записью; бюджет 64 МиБ и не больше двух записей на кусок, вытеснение по давности растра; вставка только после записи без ошибки и без выпавшего глифа; при `Full(DamageOff)` кэш не читается ни окном, ни offscreen-слотом; паника растра сбрасывает записи (ADR-0304 §10); вытеснения считаются до первого отправленного кадра, байты – по ёмкости; кусок с внешней текстурой, своим клипом, слоем или элементом `draw_order` не кэшируется). Смена формата цели эпоху не продвигает: ни одна запись не держит конвейер (ADR-0304 §9). Записи владельца сцены уходят, когда ни один слот и ни один `Renderer` не рисует его линию (слот отсоединён или рисует версию другого владельца; `GpuContext::detach`, `recording_cache.rs`); счётчики в `FrameReport` не построены: вне тестов кадр их никто не читает (`docs/gaps.md`). Кэширование куска со своим клипом не построено по замеру: свой клип открывает только кусок художника, который сам режет холст (рябь чернил, изображение оформления на круге, дорожка слайдера, индикатор страниц), а клип объекта отрисовки – запись эффекта над куском, которую вставка уже берёт; в `raster_share` при N = 60 таких кусков 0 из 7 200, в сцене Material (панель приложения, список из двенадцати строк с иконками, флажками и переключателями, чипы, кнопка, карточка, панель навигации) 0 из 82 в покое и 1 из 83 во время ряби – сами чернила, которые перерисовываются каждый кадр (`docs/gaps.md`) | `flui-engine` lib, lavapipe: `tests::version_readback::a_frame_counts_the_chunks_it_records` (полный кадр ряда из 4 границ входит в 5 узлов и пишет 4 куска без вопросов отсечению; частичный кадр над одной границей входит в 2 узла, задаёт 5 вопросов, пишет 1 кусок за 1 проход; пропущенный кадр – нули; падает без счёта); `…a_caret_blink_records_as_many_chunks_at_any_list_size` (половина движка G1: каретка над границей списка из 1 000 и из 10 000 границ строк, 4 мигания – счётчики равны на двух размерах, 4 записи куска каретки за 4 прохода; без отсечения слота – 4 012 против 40 012 входов в узлы; с обходом частичного кадра без отсечения – 4 против 13 624 записанных кусков); `…a_cached_chunk_replays_the_command_stream_it_recorded` (8 кусков: текст, прямоугольники, градиент, путь, образ и ещё раз текст, градиент и путь; второй полный кадр: `chunks_recorded = 0`, 8 попаданий, IR байт в байт как у первого, пиксели равны; падает без кэша, без сдвига `index_start` и `stop_offset`); `…an_atlas_reset_misses_every_cached_recording` (строки: кадр между – 8 попаданий; `reclaim(Critical)`, смена источника шрифтов, сброс атласа образов – 0 попаданий, 8 кусков заново, пиксели как у нового рендерера; каждая строка падает без своего продвижения эпохи, строка-контроль – без кэша); `…a_frame_not_shown_is_retried_without_recording` (в движке нет пути, повторяющего удержанную версию, поэтому повтор – вынужденный полный кадр: после кадра, упавшего после начала, – 0 записей и 8 попаданий; после паники после записи – 8 записей заново и 16 вытеснений, 8 от `reclaim` перед паникой и 8 от паники; пиксели как у нового рендерера; падает без кэша, без сдвига `index_start` и `stop_offset`, если паника не сбрасывает записи и если вытеснения забираются до отправки); `…a_recording_spliced_after_another_prefix_equals_one_recorded_there` (10 строк: первый элемент сливается с префиксом или нет, прямоугольники, пути с поглощённым и выросшим первым пакетом, градиенты, глифы, скруглённый клип с другим радиусом, путь, текст, целиком скрытый scissor клипа, и путь, чьи пакеты сливаются, как при записи на месте; IR вставки равен записи на месте при `DamageOff`, пиксели равны; падает без кэша, без слияния первого элемента, без сдвига `index_start`, `stop_offset`, поглощённого пакета и индекса выросшего пакета, без замены клипа, если `DamageOff` не выключает чтение; строка пути, текста и пути – если пакет после опустевшего прогона не проходит правило слияния); `…a_target_fill_drawn_at_a_new_size_fills_the_new_size` (`draw_color` через `HeadlessRenderer::render_scene` на 32² и 64² как у нового рендерера; падает без размера в ключе); `gpu_context::tests::an_offscreen_frame_with_damage_off_records_every_chunk` (падает, если offscreen-слот читает кэш при `DamageOff`), `…a_slot_of_another_format_replays_the_recordings_of_the_first` (падает, если смена формата продвигает эпоху); `glyph_atlas::rasterizer_tests::a_glyph_the_atlas_cannot_place_leaves_no_slot_log` (падает, если выпавший глиф не отмечен); `recording_cache::tests::*` (ключи `RasterKey`/`AmbientKey`, бюджет и порядок вытеснения, две записи на кусок, эпоха; падают при обратном порядке, при вытеснении самой свежей записи куска, без размера цели); `tests::version_readback::a_chunk_moved_by_whole_pixels_hits_the_recording_cache` (27 строк: текст, прямоугольник со скруглённым и кругом, повёрнутые прямоугольник, круг и текст, линейный градиент на прямоугольнике, скруглённом прямоугольнике и пути, радиальный и угловой градиенты, аналитическая и многослойная тени, сектор дуги, путь, образ, дробное смещение, сдвиг вверх и влево, текст через 0 по вертикали и горизонтали и на границе бинов, текст, сдвинутый на 4096 пикселей, текст у границы строки и у границы бина, сдвинутый на 1024 пикселя, DPR 2 и 1,25, текст под клипом, который его держит, под клипом, который режет и движется с ним, и под неподвижным режущим клипом – попадание, IR как у записи на новом месте при `DamageOff`, пиксели равны (кадр захвата пишет и глифы, скрытые scissor, поэтому он сверяется с `DamageOff` по пикселям); сдвиг на полпикселя – промах; строки попаданий падают без сдвига во вставке, строки текста через 0 и далеко от 0 – со старым размещением глифов, строки у границ – если целые пиксели переноса сложить со смещением до разбиения, строки теней, радиального и углового градиентов, повёрнутого текста и дуги – без сдвига своего поля, строка промаха – без дробной части в `RasterKey`), `pixel_shift::tests::a_shift_moves_exactly_the_device_positions` (13 строк: каждый тип экземпляра сдвигает ровно свои позиции устройства), `flui-painting` `parley_oracle_contract`: `placed_glyphs_move_with_whole_pixels` (через 0, на границе бинов, в том числе у пера левее 0, на 4096 и 1,5·10⁶ пикселей, при масштабе 1 и 1,25; падает со старым усечением и если сложить целые пиксели со смещением в `f32`), `placed_glyphs_omit_a_pen_the_split_would_saturate` (падает без проверки пера) и строка `whole-pixel moves` в `subpixel_split_is_total_across_the_float_domain` (падает со старым усечением), `recording_cache::tests::a_raster_key_holds_the_fraction_and_the_origin_the_whole_pixels` (падает с переносом целиком в ключе), `…a_move_between_origins_is_their_difference_in_whole_pixels` (разность точна на концах диапазона; падает без сдвига прямоугольника); замер в release на lavapipe, 60 кусков (прямоугольник и пять строк по 30 знаков), сдвиг на 1 px за кадр, медиана за 200 кадров: 60 попаданий за кадр; запись кадра (`record_frame_content`: обход, запись и вставка) 1,05–1,13 мс с кэшем против 2,46–2,51 мс при `DamageOff`; весь `render_scene` около 12 мс в обоих случаях, его съедает растеризация lavapipe в `render_to_texture`; `tests::version_readback::scroll_one_row_under_fixed_clip` (список из подписанных прямоугольников под неподвижным клипом, края которого режут строку и её глифы, прокрутка на строку и на пиксель за кадр: после допуска каждая видимая строка попадает, обрезанные краем тоже, `chunks_recorded = 0`, каждый кадр равен кадру с непрочитанным кэшем; падает со scissor в ключе и если кусок при захвате отсекает глифы по своему scissor), `…a_chunk_under_two_clips_draws_each_from_one_recording` (одна запись куска под двумя клипами, режущими его текст с двух сторон, вставляется под каждым с IR и пикселями кадра, пишущего его дважды; падает со scissor в ключе, с отсечением при записи и без отсечения при вставке); G4 (прокрутка на целую строку под неподвижным клипом, release, lavapipe, медианы кадров 5–200, три прогона): N = 10/30/60 видимых строк – с scissor в ключе 7/27/57 попаданий и 4 записи за кадр, запись кадра 64–65/128–140/200–209 мкс; с клипом при вставке 11/31/61 попадание и 0 записей, 57–78/101–106/164–179 мкс, около 2 мкс на попадание; весь кадр в пределах шума (0,8/2,4/4,4 мс, растеризация lavapipe); частичный кадр не растёт с размером сцены при постоянном damage: отсечение пропускает подряд идущие куски одного родителя блоком (`SubtreeCull::chunks_missed`, блоки по 16, 256, … записей с объединением границ, которые содержимое строит при сборке), а `C` выбора региона складывается из чисел границ – `layer_walk::tests::a_partial_walk_over_one_boundary_tests_blocks_not_every_chunk` (сетка из 100 и из 10 000 квадратов в одной границе, damage над одним: входит в 1 кусок, тестов отсечения 40 и 68, не больше чем вдвое больше; с покусковым отсечением 100 против 10 000 – падает), `layer_it::a_cull_skips_a_run_of_chunks_only_where_it_skips_each` (300 случайных содержимых до 616 записей с переносом, поворотом, клипом, размытием и слотами: пропущенный прогон – только куски родителя первого, каждый из которых отсечение пропустило бы и поодиночке, `chunks_missed = 0` ровно там, где кусок встречает прямоугольник (`rects_met_by_chunk`); прогон из 4 095 кусков сетки 64 × 64 под самой границей и под одним переносом пропускается за 49 и 81 тест, а кусок, на котором прогон остановился, второй раз не тестируется; число команд содержимого – сумма по кускам; падает без проверки родителя блока, без объединения границ, без уровней блоков (4 096 тестов, и только под эффектом тоже) и без запоминания куска остановки); `raster_share` (X11 под Xvfb, lavapipe, 1200², медианы 30 кадров), одна ячейка под своей границей при N = 10/30/60 (200/1 800/7 200 кусков): CPU растра 0,57/0,73/1,16 мс и 203/1 803/7 203 теста отсечения до, 0,55/0,59/0,66 мс после (блоки в одном выделении, кусок остановки прогона не тестируется второй раз; число тестов бенч не печатает); восемь ячеек 0,66/1,14/2,74 мс до, 0,80/0,82/0,90 мс после; закрытие damage двух дальних ячеек (сумма команд версии) 7/39/147 мкс до, 2/2/2 мкс после; записи линии, которую не рисует ни одна цель, уходят: `tests::version_readback::a_slot_that_draws_another_owners_version_drops_the_first_owners_recordings`, `…a_renderer_frame_of_another_owners_version_drops_the_first_owners_recordings`, `recording_cache::tests::a_lineage_no_target_draws_drops_its_recordings` |
| RS10 | | готова: после `NotShown` сцена держит удержанную версию долгом рядом с целью (размер в пикселях устройства и DPR), повтор будит кадр (`wake_frame()`), и кадр, чей paint ничего не меняет, публикует её снова (`PresentationScene::held_retry`, `RetryDraw::Republish`); `mark_needs_full_repaint_for` из повтора убран. Долг гасит только вердикт (показана эта версия или более поздняя её линии; подтверждение, пришедшее, пока кадр держит сцену, применяется при её возврате) или новая применённая версия; повторная публикация его не гасит. Долг оставляет только кадр текущего дерева, и более старая версия не заменяет более новый долг. Другая цель или более новая версия перерисовывают дерево целиком; перерисовка, о которой просит хост (пересобранное устройство, восстановленная поверхность, сменённый дисплей, отпущенный исполнителем рисовальщик – `RasterSender::painter_epoch`, хост читает его перед каждым кадром), рисует как любой грязный кадр. Движок рисует каждый повтор после `NotShown` полным кадром (`RasterReset`), воспроизводя куски из кэша записей | `flui-runtime` `tests/main.rs`: `not_shown_retry::a_frame_not_shown_is_retried_from_the_held_version` (через `HeadlessHost`: `nodes_painted = 0`, `scene_ops = 0`, показано изменённое дерево; падает при возврате `RetryDraw::Repaint`), `…::a_not_shown_retry_repaints_when_the_held_version_is_stale` (строки: без изменений, другой размер, поздний `NotShown` более старого кадра); `presentation_scene::tests::a_withheld_version_is_republished_only_for_its_own_target` (размер, DPR, оплата долга, повторная публикация и более старый долг его не гасят; падает без проверки цели, если `republish` гасит долг и если `owe` заменяет более новый долг), `…::a_version_shown_while_the_scene_is_lent_pays_its_debt_on_return` (падает, если подтверждение одолженной сцены теряется); `flui-app` `raster_host::tests::a_withheld_frame_retried_over_a_reset_painter_paints_a_new_version` (строки: без изменений, устройство пересобрано за один ход, паника отрисовки соседнего окна; новая версия, полный кадр; падает без `follow_painter` и без каждого из двух счётов исполнителя); `flui-engine` (lavapipe) `gpu_context::tests::a_withheld_slot_is_retried_in_full_after_its_siblings_panic` (паника соседнего слота считается в `painter_epoch`, полный повтор рисует то же, что новый рендерер; падает без счёта в `service`) и `tests::version_readback::a_frame_not_shown_is_retried_without_recording` (в движке нет пути, повторяющего удержанную версию, поэтому тест ведёт вынужденный полный кадр той же версии: после кадра, упавшего после начала, – 0 записей и 8 попаданий; после паники после записи – 8 записей заново и вытеснения от паники и `reclaim` перед ней; пиксели как у нового рендерера); perf `not_shown_retry` (G6: `nodes_painted = 0`, `scene_ops = 0`, новый файл baseline) |
| RS13 | | готова (пункт ADR-0304 в `docs/gaps.md` держит остаток движка: кэш записей и проходы региона, не RS13): кадр текстуры повреждает только своих пользователей – хост растра (`RasterHost::submit`, `crates/flui-app/src/app/runner/raster_host.rs`) складывает с damage публикации `SceneVersion::texture_damage` по кадрам и снятиям текстур, которые снимок везёт: следы на устройстве всех прикреплённых записей версии, рисующих эти текстуры (индекс пользователей текстур по рисованиям текстуры в кусках; текстура – рисование в картинке, отдельного слоя нет), замкнутые по §6; текстура без пользователей не повреждает ничего. Кадр текстуры без изменений сцены – повтор удержанной версии (ADR-0304 §8): реестр держит кадр до того, как хост его возьмёт, и будит рантайм; удержанная версия должна публикацию, пока она применена под цель, по которой конвейер раскладывает сейчас, окно не отказало в ней и ждёт снятие текстуры или кадр текстуры, которую рисует прикреплённая запись версии (`PresentationScene::owes_texture_frame` поверх `TextureRegistry::has_updates_for` и `SceneVersion::draws_texture`; O(1) без ожидающих кадров); этот один предикат читают гейт раннера (`UiRuntime::has_pending_tree_work`, с удержаниями работы дерева), допуск сегмента и повтор; сегмент, который ничего не нарисовал, публикует удержанную версию (без damage сцены после показа); смена цели (`SceneTarget::of` корневых ограничений и масштаба конвейера) ничего не должна – кадр несёт перерисовка, которую она просит, а перерисовка, ждущая ввода, не оставляет гейту работы; текстура вне экрана (offstage) и окно, отказавшее в версии (`SubmitVerdict::Refused`, ADR-0334 §4), не стоят кадра, пока версия текущая и растр не показал её или более позднюю версию её линии – кадры ждут в реестре, новейший на id; окно с умершим исполнителем растра забирает кадры в перенос слота; хост растра и безголовый синк берут обновления в хранимый буфер (`TextureRegistry::take_updates_into`), безголовый синк – из реестра того окна, чья линия публикуется; `Texture` не перестраивается и не перерисовывается на кадр (слушатель, ревизия и `TextureListener` удалены); кадр без обновлений текстур ничего не публикует (G3). input regions, наблюдение за лидерами и hit-test последователей читают применённую версию: рантайм сообщает её `PipelineOwner::scene_applied`, который берёт с неё преобразование каждого последователя (`SceneVersion::follower_transform`, по нему же рисует движок) для hit-test и input regions и геометрию каждого наблюдаемого лидера (`leader_size`, `leader_origin`), а затем собирает input regions (`stage_input_regions`, `crates/flui-runtime/src/ui_runtime/frame.rs`); ссылка инспектора строится из `SceneNodeId` узла и разрешается только в версии его линии (`crates/flui-layer/src/scene/inspect.rs`). Оверлей производительности – узел рантайма, слот корня после узла кадра: жёсткий клип по его границам (под масштабом при dpr ≠ 1) над одним куском, в который рантайм записывает метки (`crates/flui-runtime/src/performance_overlay.rs`, `PresentationScene::compose_overlay`); числа, поколение шрифтов и dpr те же – кусок и его версия остаются, не пишется ничего и damage нет; новые числа – новая версия одного куска, damage в его границах, кэш записей других кусков не трогается (ключ – версия куска); выключенный оверлей снимает узел и ничего не публикует, кадр без работы не публикует сцену и с оверлеем (G3). Слоя оверлея больше нет: эффект содержимого – `Effect`, любой слой, кроме картинки (canvas-слой, слой текстуры и слой нативного вида удалены: картинка – единственный лист рисования) | `flui-app` lib: `raster_host::tests::raster_host_damage_matrix`, строка `a_texture_frame_damages_only_its_users` (пустой патч и кадр текстуры – один прямоугольник пользователя; патч в другом месте – его прямоугольник и пользователь; кадр текстуры без пользователей – `Unchanged`; снятие текстуры – пользователь; падает без сложения в `RasterHost::submit`: пустой патч доходит `Unchanged`), строка `a_texture_frame_over_most_of_the_surface_draws_in_full` (пользователь на половину поверхности и патч рядом – `Full(AboveThreshold)`; падает без `RasterBase::thresholded` после сложения), строка `a_full_frame_reads_no_texture_users` (полный кадр не читает пользователей; падает без проверки `Full` перед сложением), строка `a_replaced_texture_frame_still_damages_its_users` (кадр текстуры, вытесненный в очереди потока растра, повреждает пользователя через выжившего; падает без сложения damage в `executor/sender.rs`); `layer_it` `scene_patch_damage`, строка `a_texture_frame_damages_the_footprint_of_its_users` (два куска с рисованием текстуры, один под backdrop-размытием: след и то, что размытие читает; соседний кусок и неприкреплённый пользователь – нет; падает без замыкания по §6 и без проверки прикреплённости в `Geometry::node_links`); `flui-widgets --test perf`: `perf_a_texture_frame_republishes_the_held_version` (сценарий `texture_frame`: `builds_run`, `nodes_laid_out`, `nodes_painted`, `scene_ops`, `damage_rects`, `damage_full` = 0, одна отправка той же версии, синк берёт кадр; падает без повтора в `draw_prepared_frame_for_presentation`: отправки нет; и со старым `Texture`: `builds_run = 3`), `an_idle_frame_after_a_texture_frame_publishes_nothing` (строка G3: после взятого кадра 10 запрошенных кадров – ноль отправок и аллокаций), `texture_frames_between_two_frames_go_out_in_one_publication` (три кадра двух текстур – одна публикация с новейшим кадром каждой; падает без повтора), `a_texture_frame_rides_the_frame_of_a_tree_change` (кадр текстуры при изменении метки уходит с этим кадром, `nodes_painted` как у одной метки; со старым `Texture` 11 против 9); `flui-runtime` lib `frame_pacing_and_pump_matrix`, строки `external_textures::a_fed_frame_republishes_the_held_version` (та же версия, `Unchanged`, кадр текстуры), `a_texture_frame_not_taken_is_published_again` (кадр, удержанный `NotShown`, уходит с повтором), `a_hidden_texture_repaints_nothing` (ноль отправок и ноль работы после скрытия; падает, если предикат не спрашивает версию: 3 отправки), `a_frame_fed_during_a_submit_is_still_owed` (кадр, поданный внутри `submit` после взятия обновлений, виден гейту после `mark_rendered`; падает без члена текстур в `has_pending_tree_work`), `a_refused_window_costs_no_texture_frame` (окно `Refused`: ноль отправок на кадр продюсера; падает без `SceneSlot::refuse`: 3 повтора), `a_shown_refused_version_takes_texture_frames_again` (из двух повторов одной версии в полёте первый отвергнут, второй показан – следующий кадр текстуры уходит; падает без снятия отказа в `PresentationScene::completed`), `a_texture_frame_while_a_new_size_waits_owes_nothing` (кадр при новом размере, раскладка которого ждёт ввода: `has_pending_work()` ложно; падает с предикатом без цели); `layer_it` `texture_registry`, строки `a_frame_nothing_draws_owes_no_publication` и `taking_into_a_kept_buffer_folds_as_merge`, и `scene_patch_damage`, строка `a_version_draws_only_the_textures_of_attached_users` (каждая падает без своей проверки); `flui-testing` `headless_host::each_window_takes_its_own_texture_frames` (падает, если синк берёт только реестр основного окна) и lib `host::tests::a_frame_in_a_lineage_a_reload_renewed_takes_its_texture_frames` (горячая перезагрузка обновляет линию в том же прогоне; падает без `HeadlessSink::claim_textures`); `flui-widgets --test perf` `perf_a_texture_frame_republishes_the_held_version` после прогревочного кадра: `allocations = 0`, `allocated_bytes = 0` (база переписана с 1/96; падает с `take_updates` в синке: 1 аллокация, 96 B); `flui-app` lib `raster_host::tests::a_texture_frame_reaches_the_slot_as_its_users_damage` (рантайм и хост растра: слот перерисовывает прямоугольник пользователя текстуры; падает без повтора: кадр не доходит) , `a_refused_window_costs_no_texture_frame` (размер, отвергнутый устройством, и паника рендера: ни отрисовки, ни долга на кадр текстуры, следующее изменение окна берёт кадр; падает без `SceneSlot::refuse`: работа остаётся должной и 5 отрисовок против 2) и `a_window_whose_attach_the_raster_thread_does_not_answer_is_kept` (окно умершего исполнителя: реестр пуст после `submit`; падает без переноса в `RasterHost::submit`); `flui-objects` `render_object_harness`: `harness_follower_layer_hit_tests_at_resolved_position_across_repaint_boundaries`, `harness_follower_layer_hit_tests_under_a_scaled_leader`, `harness_input_regions_follow_a_follower_to_its_resolved_position` (hit-test и input regions по версии); `flui-rendering` `leader_watch::a_moved_leader_is_heard`, `a_late_watch_starts_from_the_committed_leader`; `flui-testing` `inspect::a_layer_id_names_its_boundary_while_it_stays` (ссылка держится через кадры, ссылка другой линии, поколения или записи – `Gone`); `flui-runtime` lib: `presentation_scene::tests::the_overlay_records_its_readout_only_when_it_changes` (те же числа – `Unchanged` и тот же кусок; падает без сравнения показанного: damage в границах оверлея; новые числа – новая версия в границах; зарегистрированный шрифт – новая версия, падает без поколения шрифтов в сравнении), `a_lent_text_context_keeps_the_overlay_shown`, `ui_runtime::tests::performance_overlay::performance_overlay_matrix` (строки `the_overlay_is_one_chunk_under_a_clip_to_its_bounds` при dpr 1 и 2, `an_overlay_frame_changes_no_other_chunk`: перерисованный текст с оверлеем оставляет версию куска другого текста и содержимое корня, `the_overlay_off_publishes_nothing`: кадр без работы – ничего, с оверлеем и без), `performance_overlay::tests::performance_overlay_readout_rows`; `flui-engine` `parley_runs_read_back`, строка `changing_frames_register_only_the_faces_they_name` |
| RS20 | #3493 | слита вне дорожек; остатка нет | `const`-проверки размера `DrawOp` и `RecordedOp` в `display_list/mod.rs` |
| RS21 | #3494, #3504, #3507 | слита вне дорожек; остатка нет | `git grep` удалённых имён вне `docs/plans` пуст |
| RS22 | #3496 | слита вне дорожек (ADR-0413, ADR-0414); открыт остаток: цепочка ADR-0092; `scene3d` без производственного вызова записан в `docs/gaps.md` | `warm_frame_allocations::warm_rect_gradient_text_record_allocates_nothing` |
| RS23 | #3498 | слита вне дорожек; остатка нет | `cubic_resample_readback::cubic_resamplers_match_2d_four_channel_oracle_and_feather_backdrop_edges` |
