# engine-capabilities: задачи

- **Статус:** утверждена 2026-12-15 (решение владельца: спека и серия PR, по одному на задачу).
  Работа идёт по направлениям (раздел «Программа по направлениям», решение владельца
  2026-12-16); задача T входит в своё направление, её состояние в таблице «Задачи».
- **Дизайн:** [design.md](design.md); требования: [requirements.md](requirements.md)
- **База:** `main` @ `a94539a482`; аудит подсистем на `70ca2dced6`. Пути и строки сняты поиском;
  перед правкой сверить.

## Правила исполнения

- Задача это один PR, у задачи с ADR сначала PR записи, потом PR кода; `main` после каждого
  собирается и проходит CI. Тело PR называет, что он делает с конвейером рендера (AGENTS.md,
  «Build what is accepted before designing further»): закрывает запись `docs/gaps.md`, исправляет
  дефект или несёт свой ADR.
- Код задачи с решением не попадает на `main` раньше принятой записи. Номер ADR берётся при
  открытии PR записи: свободный на `main` и не занятый открытым PR.
- Задача, которая меняет тип `flui-painting`, проводит его до движка и до экспорта фасада в
  том же PR; виджет над ним не входит.
- Прогон, которого нет на CI (реальный драйвер, HDR- или P3-дисплей, импорт поверхности на
  устройстве), становится строкой `crates/flui-native/platform-parity.toml` в PR задачи.
- Число «до» задача снимает первым коммитом и пишет в [design.md](design.md) рядом с числом
  «после».
- Ловушка, которую нашло чтение записи и которая не меняет решение, пишется в блок задачи
  «До кода» строкой «ловушка → тест или место в коде, которое её удержит». Задача отмечается
  сделанной, только когда каждая строка блока сходится на `HEAD`: тест находится `rg`, а
  комментарий стоит у названного места.

## Задачи

| Задача | Требование | ADR | Состояние | Зависит от |
|---|---|---|---|---|
| T1. Сглаживание контуров | EC1 | [ADR-0454](../../../adr/ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md) | код сделан и слит с main в PR #4097: проход с тесселированной геометрией рисуется при четырёх сэмплах через `RenderTarget::begin_pass` на вложении `SampleAttachments`, держателе книги памяти T13, с засевом при загрузке и понижением до одного сэмпла (`every_run_kind_draws_in_a_four_sample_pass`, `a_cached_chunk_draws_its_paths_at_four_samples`, `sample_attachments_are_shared_aged_and_bounded`, `tests/perf.rs`), эталоны на lavapipe обновлены; вложение по прямоугольнику частичного кадра (§3) строит T28, остаток Confirmation в записи «ADR-0454, four samples per pass» в `docs/gaps.md`, прогоны на устройствах в строке паритета `a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples` | нет |
| T2. Сборка конвейеров вне кадра | EC2 | [ADR-0456](../../../adr/ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md), целиком заменяет ADR-0420 | код сделан (`Implemented`): первый набор 24 конвейера вместо 36, семь режимов фигуры и градиентов в одном конвейере второго источника (8 конвейеров на семейство вместо 14), ограниченная регистрация программ (`ProgramDraws`, `MAX_REGISTERED_PROGRAMS`) на контексте, исполнителе растра и в `flui-app` (`AppConfig::fragment_program` на всех целях, `AppHandle::register_fragment_program` и `unregister_fragment_program` на десктопе) с переживанием урезания и пересборки (`window_slot_draws_executor_registered_fragment_program_on_first_frame_with_zero_builds`, `fragment_programs_configured_and_registered_via_app_handle_reach_the_backend_ahead_of_frames`), пересев `PipelineStore` при пересборке устройства, сохранение по завершении `GpuContext::step_warmup` и нулевые аллокации после прогрева (`device_rebuild_preserves_warmed_pipeline_cache_and_step_warmup_saves_once_on_completion`, `step_warmup_after_completion_allocates_nothing_and_wakes_on_new_work`), отложенный прогрев и учёт `Rgba16Float` мип-цепочки (`wide_gamut_image_with_mipmaps_builds_no_pipeline_after_warmup_and_counts_when_lazy`); не сделано: perf-сценарий окна и замеры на реальном драйвере и wasm32 (запись «A frame can still build a pipeline» в `docs/gaps.md`) | T1 |
| T3. Эллиптические углы | EC3 | ADR-0427 | сделана: сплошная заливка (`EllipticalRectInstance`), градиенты, `ImageShader`, `FragmentProgram`, SDF-слот отсечения `clip_rrect` (`RRECT_ELLIPTICAL`, `clip_masks == 0`), обводка и `draw_drrect` проверены в `elliptical_corners.rs`; строка приближения удалена из `docs/gaps.md` | нет |
| T4. Мип-цепочка декодированного изображения | EC6 | ADR-0422 | сделана (`image_mip_chain.rs`, `mipmap_readback.rs`; запись «Decoded images upload without mipmaps» удалена из `docs/gaps.md`) | нет |
| T5. Debug-группы | EC12 | не нужен | сделана (`frame::debug_group`, фича `debug-groups`, 4 теста в `painter/tests/debug_groups.rs`) | нет |
| T6. Частичный показ | EC9 | не нужен (запись `docs/gaps.md`) | сделана, прогон на устройстве за строкой паритета | нет |
| T7. Краски dart:ui: размытие маски, предел митры, квадратные точки | EC4, EC14 | ADR-0455 | сделана (`BlurStyle`, `MaskFilter::blur`, `Paint::stroke_miter_limit`, `PointMode::Points` с `PaintStyle::Fill` и квадратами; `mask_filter_miter_points.rs`, `mask_filter_and_miter_limit_affect_fingerprint_and_finiteness`); проверена направлением 14: модуль readback-тестов подключён к сборке, точки ширины 0, открытая ломаная и охват митры в повреждении добавлены | нет |
| T8. Выборка изображения: бикубика, текстурированные сетки, индексы `u32`, плитки | EC6 | [ADR-0457](../../../adr/ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md), принят | сделана на ветке `engine/image-sampling`: бикубика Митчелла при `High` (`image_sampling.rs`), анизотропия 4 у сэмплера изображения (`samplers.rs`), `VertexMode`, `VertexBlendMode`, индексы `u32` и текстурированная сетка (`textured_vertices.rs`, `record/batches/paths.rs`), плитки с полем в два текселя; что не построено, в записи «Image sampling limits ADR-0457 leaves» `docs/gaps.md` | T4 |
| T9. Программы с изображениями, программа как фильтр | EC5 | [ADR-0467](../../../adr/ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md), реализован | сделана (`ImageSlot`, `FragmentShader::try_image`/`try_f32`/`try_vec4`, `ImageFilter::Program` с `Reach`, `flui_image`, `flui_input`, `ShaderMask` с `Shader::Fragment`, `ProgramUse`/`ProgramDraws`, `RasterCounters::shader_images_missing`, исчерпывающие ветви `ImageFilter` в `closure.rs`; все тесты Confirmation ADR-0467 и ловушек T9 в `flui-painting/tests/fragment_program.rs`, `flui-layer/src/damage/closure.rs` и `flui-engine/src/tests/fragment_program_readback.rs`; запись ADR-0467 убрана из `docs/gaps.md`) | T2 |
| T10. Цвет источников и дизеринг | EC7 | [ADR-0470](../../../adr/ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md), принят; [ADR-0477](../../../adr/ADR-0477-an-hdr-image-is-scene-referred-in-the-working-target-and-a-gain-map-is-weighted-by-its-windows-headroom-where-the-image-is-sampled.md), принят | построена: ADR-0470 и ADR-0477 (`cICP` через `png`, PQ и HLG, карты усиления JPEG, `image_sample` с запасом окна); остаются заряд изображений и карт в бюджет ADR-0461 (ждёт T13), чтение карты материалами 3D и карточками (`docs/gaps.md`), время GPU выборки с картой и прогоны на HDR-, P3- и Ultra HDR-устройствах | нет |
| T11. Нативные поверхности на каждой платформе | EC8 | ADR-0444 | сделано: построены кэш импортов по `(buffer_id, generation)` через `MemoryLedger` с 4K60 тестом (`< 1 мс/кадр`), однократный `warn` отказа на текстуру и устройство, `sampled` по устройству, readback DXGI shared handle на Windows RTX 3070 Ti, `IOSurface` (Metal) и `AHardwareBuffer` RGBA/BGRA (Android Vulkan); аппаратные прогоны Linux/Apple/Android записаны строками паритета; Web остаётся на копии с CPU | да |
| T12. Снимок слоя и сцены из окна | EC10 | [ADR-0472](../../../adr/ADR-0472-a-window-snapshot-is-a-ticketed-copy-of-its-retained-image-answered-once-on-the-owners-thread.md), предложен | не начата | T28 |
| T13. Одна книга памяти движка: потолок, один проход, давление | EC11 | [ADR-0461](../../../adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md), реализован | сделана целиком: книга, такт, бюджет, один порядок и давление (`memory::tests`, `memory_tests.rs`, `tests/memory_ledger.rs`), `AppConfig::memory_budget` (`app_memory_budget_reaches_the_raster_backend_and_the_web_runners_request`), допуск `TextureCache` и освобождение отдельных страниц атласа (`texture_cache_refuses_upload_past_hard_limit_without_corrupting_cache`, `an_emptied_atlas_page_is_released_individually_while_another_page_keeps_live_entries`), сверка с счётчиками wgpu в пределах 5% (`ledger_gpu_bytes_match_wgpu_internal_counters_within_five_percent`); запись ADR-0461 убрана из `docs/gaps.md` | T1 (те же файлы) |
| T14. Измерение кадра: кольцо меток, фазы, Tracy, оверлеи | EC12 | [ADR-0459](../../../adr/ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md), выполнен | сделана: §1 (`device/timestamps.rs`), §2 (`RasterPhases`, `frame/phases.rs`, поля `raster_*_us` события `frame telemetry`), §3 (`device/tracy.rs`) и §4 (`DebugOverlays`, `blit/overlay.rs`, `painter/overlay_marks.rs`, `AppConfig::debug_overlays`, `overlay.set_debug_overlays`; запись ADR-0459 §4 удалена из `docs/gaps.md`); прогоны на устройствах за строкой `gpu-frame-time` в `platform-parity.toml` | T1 (те же файлы) |
| T15. Золотые кадры каждого вида | EC13 | ADR-0400 §6 | сделана (`images_and_filters`, `color_filters_and_shader_masks`, `paths_strokes_and_dashes`, `oklab_gradients`, `damaged_partial_repaint` + исчерпывающий тест `every_draw_op_and_layer_kind_is_covered_by_goldens`; пункт о покрытии убран из `docs/gaps.md`) | T1, T3, T7; кадры T9, T16 и T17 пишут сами эти задачи |
| T16. Цепочка фильтров фона | EC15 | [ADR-0468](../../../adr/ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md), принят | сделана: `filter_chain::lower`, `backdrop::Geometry::plan` по цепочке, `chain::apply`, `pass_target_sizes`, `chain_cost`; проверка в разделе задачи | T29 |
| T17. Перспектива в командах холста | EC16 | [ADR-0465](../../../adr/ADR-0465-a-canvas-op-recorded-under-a-perspective-row-is-refused-at-recording-and-perspective-is-drawn-by-a-transform-layer.md), принят | сделана (`Matrix4::has_perspective_row`, `TransformRefusal`, `RefusedOps::perspective`; `perspective_refusal_contract`, 10 рядов в `flui-painting/tests/perspective_refusal.rs`; `plane_map_and_has_perspective_row_read_the_w_row_over_edge_matrices`, `a_save_layer_under_a_perspective_row_with_a_destructive_blend_leaves_its_clip`, `a_command_matrix_with_a_perspective_row_stops_a_debug_build`, `a_command_matrix_with_a_perspective_row_draws_nothing_past_the_debug_check`; запись `docs/gaps.md` переписана) | нет |
| T18. Изоляция паники слоя | EC17 | [ADR-0478](../../../adr/ADR-0478-a-render-object-whose-paint-panics-is-left-out-of-its-frame-poisoned-until-marked-again-and-reported-as-a-contained-panic.md), принят | сделана (`crates/flui-rendering/tests/paint_panic.rs`, 12 тестов с рядами; `frame_failure_paint_tests`, `flui-testing` `paint_panic.rs`, `a_window_whose_first_frame_paint_panics_fails_its_open` на обоих хостах; запись движка в `docs/gaps.md` остаётся) | нет |
| T19. Режим показа от приложения и растровый поток хостов | EC18 | [ADR-0462](../../../adr/ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md), выполнен | код сделан на ветке `engine/swap-mode` (`surface::pacing::SwapChoice`, `swap_mode_tests`, `a_presented_frames_grant_is_the_windows_and_decides_its_refresh_pacing`); прогоны на устройствах открыты (строки `swap-mode-*` в `platform-parity.toml`); перевод хостов на растровый поток не начат | нет |
| T20. Гамма и контраст текста, маршрут цветных глифов | EC19 | [ADR-0471](../../../adr/ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md), принят | сделана (`resources::glyph_coverage::tests`, `painter::tests::glyph_coverage`, `painter::tests::colour_glyph_route`, `tests::colour_glyph_readback`, `text_zoom_readback` с эмодзи; строка паритета `text-weight-against-the-platforms-text`; золотые кадры текста ниже) | T10, T43 |
| T21. LCD-сглаживание текста | EC19 | [ADR-0475](../../../adr/ADR-0475-text-stays-grayscale-and-lcd-coverage-waits-on-an-opaque-target-known-at-record-time-and-an-unmixed-presentation.md), реализован: LCD нет | сделана (`glyph_masks_are_one_channel`; запись ADR-0475 удалена из `docs/gaps.md`) | T20 |
| T22. SVG-глифы | EC19 | [ADR-0476](../../../adr/ADR-0476-an-svg-glyph-is-read-by-a-bounded-subset-interpreter-into-the-colour-glyph-canvas-and-draws-its-outline-where-it-uses-more.md), построен | сделана на ветке `engine/svg-glyphs`: `glyphs::svg` (документ, преобразование, растр), порядок COLR, SVG, страйк, контур, `has_svg`, счётчик `svg_glyphs_drawn_as_fallback`; проверка в разделе задачи | T20, T43 |
| T23. Записи против кода | нет (дефекты записей) | не нужен | сделана (`two_windows_whose_glyphs_overflow_a_page_together_grow_it_once_and_rasterize_each_glyph_once`, ниже) | нет |
| T24. Ошибки GPU кадра в его исходе, одна классификация, один владелец долга | EC20 | [ADR-0460](../../../adr/ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md), принят | сделана (native и browser WebGPU §1) | T1 (те же файлы) |
| T25. Одна последовательность кадра | EC23 | не нужен | сделана (`GpuContext::draw_slot`, `OffscreenSlot::render`; `every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path`) | T24 |
| T26. Одна таблица режимов смешивания | EC23 | не нужен | сделана (`shaders::blend_mode_number`, константы `BLEND_*` в `blend_math.wgsl`; `every_blend_mode_has_one_number_in_wgsl_and_rust`) | нет |
| T27. Геометрия контура: пунктир, ключ кэша, пределы, атлас | EC24 | не нужен (внутри ADR-0098, ADR-0454, ADR-0306) | сделана (ветка `engine/path-geometry`; проверка в разделе задачи) | T1 |
| T28. Частичный кадр по цене повреждения | EC22 | [ADR-0464](../../../adr/ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md), предложен, заменяет второй абзац ADR-0100 | не начата | T1, T24 |
| T29. Предел ядра фильтров | EC15 | не нужен | сделана: `MAX_BLUR_RADIUS`, маршрут с уменьшением входа, `blur_kernel_sigma` и `kawase_tap_offset`, `MAX_MORPHOLOGY_RADIUS`, ограниченное замыкание размытия фона, период периодического размытия; проверка в разделе задачи | нет |
| T30. Ленивое декодирование KTX2 | EC6 | [ADR-0474](../../../adr/ADR-0474-an-image-holds-pixels-or-ktx2-blocks-and-a-ktx2-image-decodes-only-for-an-upload-that-needs-it.md), построен | сделана: `Image::content`, формат пикселей это `Image::pixels` из T10 (`Rgba8` у KTX2); проверка в разделе задачи | нет |
| T31. Границы модулей движка | нет (ARCHITECTURE.md) | [ADR-0458](../../../adr/ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md), предложен | не начата: код после слияния T1 | T1 |
| T32. Отчёт о понижении устройства | EC21 | не нужен | сделана (`DeviceReport`, `AppHandle::device_report`, `BackendRefusal`; `the_report_names_each_limit_the_adapter_lowered`, `the_probed_device_reports_the_adapter_and_limits_it_was_granted`, `the_handle_reports_the_device_the_windows_draw_on`, `each_backend_refusal_reaches_the_host_with_wgpus_words`) | нет |
| T33. Устойчивость золотых кадров | EC13 | ADR-0400 §6 | не начата | нет |
| T34. Обход слоёв: кусок с ошибкой вне кадра, одна стопка состояния | нет | [ADR-0463](../../../adr/ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md), реализован | сделана (долг внешней текстуры у реестра §3, освобождение слотов глифов при откате, одно преобразование `ImageFilter`, тест ошибки в поверхности сетки, `first_left_out` в `frame telemetry` и `SubtreeCullScratch` без аллокаций глубже 8 узлов); остаётся охранник `offscreen.rs` (ждёт ADR-0458, запись в `docs/gaps.md`) | нет |
| T35. Запись и воспроизведение: мёртвое состояние и привязки тёплого кадра | нет | не нужен | сделана: убраны мёртвые `reclip`/`same_clip`, одна текстура рампы градиентов на кадр (`GradientStopRamp`), привязки `clip_table`, `tess_clip` и `background_clear` с динамическим смещением, обновление внешних текстур на месте и кэш их групп привязок, счётчик `GpuWork::bind_group_creations` (`warm_frame_creates_no_textures_or_bind_groups`, `twenty_gradient_segments_sample_their_own_stop_rows_across_ordered_and_early_z`) | T1, T13 |
| T36. Граф проходов: мёртвое планирование, корзины размеров | нет | не нужен | не начата | T1 |
| T37. Оффскрины слоёв по содержимому и свёртка непрозрачности | нет | не нужен (внутри ADR-0102 §6) | код на ветке `engine/layer-offscreen-and-opacity`: `offscreen_layer_bounds` (`2 304 B` на иконке 24×24 в 3840×2160 против `33 177 600 B` у `BlendMode::Src`), прообраз выхода для `Blur`/`Dilate`/`Erode`/`Transform`/`Compose` в частичном кадре и при не-`Decal` размытии, свёртка `alpha == 0.0` и непересекающихся `SrcOver`-примитивов внутри `ClipChain::axis_aligned_interior`, точный порог `>= 1.0` без `f32::EPSILON` (раздел T37, «Проверка сделанного») | T1 |
| T38. Сетки путей на GPU | EC24 | [ADR-0466](../../../adr/ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md), реализован | сделана (`ResidentMesh` в `CachedPath`, 40-байтный `ResidentMeshDraw`, экземплярный `shape_instanced.wgsl`, проверка поколения при сращивании, `GpuWork::uploaded_bytes`, `resident_path_mesh` в `tests/perf.rs`, замер `path_scene/resident_vertices` в `design.md`) | T1, T13 |
| T39. Краска: одно правило градиента, отказы вместо пропусков | EC5 | не нужен | код на ветке `engine/paint-one-gradient-rule` (раздел T39, «Сделано»); счётчик `shader_images_missing` ждёт принятия ADR-0467 | T1, T26 |
| T40. Размытие маски на заливке шейдером, счёт для текста и изображений | EC15 | ADR-0455, реализован | сделана (`draw_mask_blurred_shader`, `device_blur_scales`, `RefusedOps::dropped_mask_filters`, `mask_filter_shapes_blur_strokes_and_every_blend_mode`, `anisotropic_and_sheared_shapes_take_per_axis_mask_sigma`, `a_blurred_point_repaints_its_full_halo_on_partial_damage`; тесты в разделе T40, «Проверка») | T29 |
| T41. Кэш текстур на учёте ADR-0461 | EC6 | ADR-0461, принят | сделана на ветке `engine/texture-cache-generations`: поколения §3 вместо эпохи при вытеснении, привязки изображений по ключу и поколению | T13 |
| T42. Цвет фона окна | EC7 | [ADR-0469](../../../adr/ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md), принят | сделана (`SceneBackground`, `frame::clear::ClearColor`, `replay::background_clear`, режим альфы при подключении; тесты раздела подтверждения ADR-0469); прогон окна с материалом за строкой паритета `backdrop-material-transparency-corners` | нет |
| T43. Глифы: цвет переднего плана COLR, выборка штрихов, рост атласа | EC19 | не нужен (ADR-0413 §2, ADR-0416 §5, ADR-0067, ADR-0122, ADR-0430) | сделана (`a_colr_foreground_glyph_paints_in_its_runs_colour`, `a_colour_animation_rasterizes_again_only_a_glyph_whose_paint_reads_the_foreground`, `a_strike_drawn_smaller_averages_the_texels_each_pixel_covers`, `glyphs_placed_before_a_page_grows_draw_after_it`, `a_font_size_animation_rasterizes_one_glyph_per_size_step`) | нет |
| T44. 3D в 2D-кадре: удержанная сцена, точное составление | EC10 | [ADR-0473](../../../adr/ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md), реализован | сделана (`scene3d/kept.rs`, `gpu_context/scene_images.rs`; модуль `gpu_context/scene_image_tests.rs`, `tests/scene3d_composite_readback.rs`, строка `content_hash_follows_equality_and_every_builder`) | T13 |
| T45. Одно покрытие полупрозрачного штриха | EC25 | новый, внутри ADR-0454 | не начата | T1 |
| T46. Тень формы по свёртке | EC3 | [ADR-0479](../../../adr/ADR-0479-a-shapes-blur-is-its-convolution-with-the-gaussian-integrated-row-by-row.md), принят | сделана: тесты `shape_shadow_readback.rs` и `a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle`, замер `shadow_fill` | нет |
| T47. Покрытие формы уже пикселя | EC1 | не нужен (внутри ADR-0103) | сделана (`subpixelShape`, `bandCoverage` в `include/sdf.wgsl`, `band_sides_stay_apart` в `bands.rs`; тесты `tests/thin_shape_coverage.rs`, `a_thin_band_is_an_instance_only_where_its_sides_stay_two_pixels_apart`, модуль `painter/tests/thin_early_z.rs`) | нет |
| T48. Цена SDF-шейдера | EC12 | не нужен | сделана: производные вынесены в однородный поток на входе, ветвления по `clip_id == 0`, `clip_kind`, `is_superellipse`, `point_weight` и биту сетки обходят неактивные поля без добавления конвейеров (24 / 196, от `-46,7%` до `-60,5%` на RTX 3070 Ti), `fill_past_box` и `ShaderFillOp` без кучи; проверка в разделе задачи | T14 |
| T49. Аналитический штрих с эллиптическими углами | EC3 | не нужен (внутри [ADR-0427](../../../adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md) §1) | сделана: тесты `elliptical_stroke_readback.rs` | нет |

Порядок задач задаёт раздел «Программа по направлениям». Задача, начатая до него (T1 в
сессии, которая его строит), доводится до конца и проверяется заново, когда до её направления
доходит программа.

## Программа по направлениям

Движок проверяется с основания вверх, одно направление за раз: направление строится только на
уже проверенных. Каждое проходит фазы A–I (исследование кода, внешнее исследование, оценка,
варианты, ADR, код, проверка, документы, независимое чтение) и кончается отчётом из 11 пунктов
в своём разделе [design.md](design.md) и в теле своего PR. Сделанные задачи направления
проверяются заново вместе с ним. Программа сделана, когда каждая строка матрицы 2027 года
(ниже) достигнута и её держит тест.

| № | Направление | Подсистемы аудита | Строки матрицы | Задачи | Фаза | Вердикт | ADR, PR |
|---|---|---|---|---|---|---|---|
| 1 | Архитектура движка: модули, владельцы, направление зависимостей | 1 | нет | T31, T23 | E: запись предложена; код после слияния T1 | REDESIGN (модули) | [ADR-0458](../../../adr/ADR-0458-flui-engines-top-level-modules-form-layers-and-import-only-downward.md) |
| 2 | Измерение и диагностика | 23 | M50–M54 | T5, T14, T15, T33 | G: ADR-0459 выполнен, T5, T14 и T15 сделаны; T33 не начата | IMPROVE | [ADR-0459](../../../adr/ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md) |
| 3 | Ошибки и восстановление устройства | 24 | M47 | T24 | G: запись принята, код и тесты сделаны (native и browser WebGPU) | REDESIGN (исход кадра) | [ADR-0460](../../../adr/ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md) |
| 4 | Ресурсы GPU и память | 13, 15 | M49 | T13 | E: запись предложена; код после слияния T1 | REDESIGN (владелец памяти) | [ADR-0461](../../../adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) |
| 5 | Бэкенды | 21 | M46 | T32 | D: запись не нужна, код T32 | KEEP | нет |
| 6 | Поверхности и показ | 22 | M43–M45 | T19 | G: запись выполнена, код на ветке `engine/swap-mode`; прогоны на устройствах открыты | IMPROVE (выбор режима) | [ADR-0462](../../../adr/ADR-0462-an-application-chooses-a-swap-mode-and-the-engine-resolves-it-against-the-surface-and-reports-what-it-got.md) |
| 7 | Шейдеры, кэш конвейеров, прогрев | 10, 14 | M48 | T2, T26 | D: новая запись не нужна | IMPROVE (одна нумерация смешивания) | [ADR-0456](../../../adr/ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md) |
| 8 | Граф сцены у движка | 3 | M34 | T34 | E: запись предложена | IMPROVE (швы обхода) | [ADR-0463](../../../adr/ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md) |
| 9 | Запись и воспроизведение | 4 | нет | T35, T13 | D: новая запись не нужна, инвалидация в ADR-0461 | IMPROVE | [ADR-0461](../../../adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) §3 |
| 10 | Путь кадра и граф проходов | 2 | нет | T25, T36 | D: новая запись не нужна, правки ADR-0460 и ADR-0461 | IMPROVE (граф без планирования, долг в четырёх записях) | [ADR-0460](../../../adr/ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md) §1, §3; [ADR-0461](../../../adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) §2, §4 |
| 11 | Повреждения и частичный кадр | 17 | M36, M37 | T6, T28 | E: запись предложена | IMPROVE (рисование на месте в одной отправке) | [ADR-0464](../../../adr/ADR-0464-a-retained-frame-draws-into-its-retained-image-in-place-inside-its-one-submission.md) |
| 12 | Композиция слоёв | 18 | M35, M39 | T17, T18, T37 | G: T17 и T18 сделаны под принятыми записями; код и тесты T37 на ветке `engine/layer-offscreen-and-opacity` | IMPROVE | [ADR-0465](../../../adr/ADR-0465-a-canvas-op-recorded-under-a-perspective-row-is-refused-at-recording-and-perspective-is-drawn-by-a-transform-layer.md) |
| 13 | Геометрия | 5 | M3, M6, M7 | T27, T38, T8 | G: ADR-0466 реализован (T38 сделана); T8 сделана по принятому ADR-0457 | IMPROVE | [ADR-0466](../../../adr/ADR-0466-a-cached-path-mesh-above-a-size-lives-on-the-gpu-and-a-draw-of-it-uploads-only-its-transform-and-colour.md) |
| 14 | Тесселяция | 6 | M4, M5 | T7 (митра, точки), T45 | G: код и тесты слиты (#4115); новая запись не нужна, ADR-0455 §3, §4 переписан | IMPROVE (открытая ломаная, охват митры, lyon 1.0.23) | [ADR-0455](../../../adr/ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md) §3, §4 |
| 15 | SDF | 7 | M1, M2, M19 | T3, T46, T47, T48, T49 | G: ADR-0479 принят, T3, T46, T47 и T49 на main, T48 на ветке `engine/sdf-shader-cost` | IMPROVE (тень формы, тонкие формы, цена шейдера) | [ADR-0427](../../../adr/ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md) |
| 16 | Сглаживание | 8 | M8–M11 | T1, T45 | G: код сделан и слит с main в PR #4097, эталоны обновлены; ждёт замера `path_scene` | IMPROVE (решение ADR-0454 строится) | [ADR-0454](../../../adr/ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md) |
| 17 | Краски и режимы смешивания | 9 | M12–M15, M20, M21 | T9, T39, T26 | E: запись предложена | IMPROVE | [ADR-0467](../../../adr/ADR-0467-a-fragment-program-reads-up-to-four-images-and-draws-as-a-filter-with-a-declared-reach.md) |
| 18 | Фильтры | 11 | M16–M18 | T16, T29, T40 | E: запись принята, T16 и T29 сделаны | IMPROVE | [ADR-0468](../../../adr/ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md) |
| 19 | Текстуры и изображения | 12 | M22–M24, M26 | T8, T30, T41 | G: ADR-0457 принят, код T8 на ветке `engine/image-sampling` (PR #4155); T41 сделана на ветке `engine/texture-cache-generations`; T30 не начата | IMPROVE | [ADR-0457](../../../adr/ADR-0457-high-quality-images-use-mitchell-bicubic-textured-meshes-use-u32-indices-and-oversized-images-tile.md) |
| 20 | Цвет, HDR, источники | 19 | M13, M25, M40–M42 | T10, T42 | E: записи предложены | IMPROVE | [ADR-0469](../../../adr/ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md), [ADR-0470](../../../adr/ADR-0470-a-colour-and-an-image-carry-wide-gamut-into-the-working-encoding-and-gradients-dither.md), [ADR-0477](../../../adr/ADR-0477-an-hdr-image-is-scene-referred-in-the-working-target-and-a-gain-map-is-weighted-by-its-windows-headroom-where-the-image-is-sampled.md) |
| 21 | Текст | 20 | M28–M33 | T20, T21, T22, T43, T23 | G: ADR-0471 принята, T20 сделана; ADR-0475 реализован, T21 сделана (`glyph_masks_are_one_channel`, LCD нет); ADR-0476 построена, T22 сделана; ADR-0480 принята, T43 и T23 сделаны | IMPROVE | [ADR-0471](../../../adr/ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md), [ADR-0475](../../../adr/ADR-0475-text-stays-grayscale-and-lcd-coverage-waits-on-an-opaque-target-known-at-record-time-and-an-unmixed-presentation.md), [ADR-0476](../../../adr/ADR-0476-an-svg-glyph-is-read-by-a-bounded-subset-interpreter-into-the-colour-glyph-canvas-and-draws-its-outline-where-it-uses-more.md) |
| 22 | Внешние поверхности | 12 | M27 | T11, T10 | D: новая запись не нужна, цвет YUV в T10 | IMPROVE | нет |
| 23 | Снимки слоя и сцены | нет | M38 | T12 | E: запись предложена | REPLACE (путь приложения) | [ADR-0472](../../../adr/ADR-0472-a-window-snapshot-is-a-ticketed-copy-of-its-retained-image-answered-once-on-the-owners-thread.md) |
| 24 | 3D внутри 2D-кадра | нет | M55 | T44 | G: код и тесты на ветке `engine/kept-scene3d` | IMPROVE | [ADR-0473](../../../adr/ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md) |

### Матрица 2027 года

Строки матрицы возможностей, с которой спека началась (код `b558cec`, 14 декабря 2026).
«Было» есть оценка того дня; направление ставит строке своё состояние после своей проверки.

| № | Возможность | Было | Направление |
|---|---|---|---|
| M1 | Прямоугольники, скругления, овалы, суперэллипсы | есть | 15 |
| M2 | Эллиптические углы скругления | частично | 15 |
| M3 | Заливка и обводка произвольных контуров | есть | 13 |
| M4 | Предел митры | есть: предел SVG (ADR-0455 §3), повреждение доходит до кончика митры | 14 |
| M5 | Точки, линии и ломаная по списку точек | есть: круги, квадраты и точки ширины 0, отрезки, открытая ломаная одним путём (ADR-0455 §4) | 14 |
| M6 | Сетки вершин | частично | 13 |
| M7 | Атласы спрайтов | есть | 13 |
| M8 | Кромка фигур на SDF | есть | 16 |
| M9 | Кромка крупных заливок контуров | частично | 16 |
| M10 | Кромка штрихов, мелких заливок и семи режимов смешивания | нет | 16 |
| M11 | MSAA на 2D-цели | нет | 16 |
| M12 | Градиенты | есть | 17 |
| M13 | Дизеринг градиентов | нет (T10) | 20 |
| M14 | Режимы смешивания | есть | 17 |
| M15 | Цветовые фильтры | есть | 17 |
| M16 | Фильтры изображения | есть | 18 |
| M17 | Фильтры в трудных случаях | частично | 18 |
| M18 | Размытие маски | есть: аналитическая инстанс-заливка форм при конформном преобразовании и размытие покрытия с сигмой по осям устройства у всех форм (включая обводку, все 29 режимов наложения, неравномерный масштаб и сдвиг), путей, линий, точек и шейдеров; изображения, атласы, сетки вершин, дуги и двойные скруглённые прямоугольники рисуются без размытия и считаются (`RefusedOps::dropped_mask_filters`, ADR-0455 §2) | 18 |
| M19 | Тени | есть: тень фигуры есть её свёртка с гауссианом (ADR-0479) | 15 |
| M20 | Фрагментные программы | частично | 17 |
| M21 | Маска шейдером | частично | 17 |
| M22 | Загрузка и сжатые форматы | есть | 19 |
| M23 | Мип-уровни | частично: `FilterQuality` выведен на `DecorationImage`, `RenderImage` и `flui_widgets::Image` (`Low` по умолчанию); нет у записей атласа и плиток больших изображений (запись «Image sampling limits ADR-0457 leaves» в `docs/gaps.md`); KTX2 с одним уровнем рисует этот уровень, и ассет, которому нужна минификация, несёт свои уровни (ADR-0474) | 19 |
| M24 | Бикубическая и анизотропная выборка | есть (T8): Митчелл при `High` и увеличении по обеим осям, `anisotropy_clamp: 4` у сэмплера изображения | 19 |
| M25 | Источники с широким охватом, HDR и float | нет | 20 |
| M26 | Изображения больше предела текстуры | частично (T8): рисование изображения идёт плитками с полем на каждом пути, изолированное покрытие тоже; у плиток один уровень; шейдер, сетка и материал с таким изображением ничего не рисуют, а кадр пишет событие после завершения; изображение с диапазоном и KTX2 за пределом отказывают (`docs/gaps.md`) | 19 |
| M27 | Внешние текстуры: видео, камера, нативные поверхности | частично | 22 |
| M28 | Растр глифов | есть | 21 |
| M29 | Вариативные шрифты, синтетические жирный и курсив | есть | 21 |
| M30 | Цветные глифы | есть | 21 |
| M31 | Гамма и контраст текста | нет | 21 |
| M32 | LCD-сглаживание | нет по решению (ADR-0475, реализован: одноканальные маски, `glyph_masks_are_one_channel`) | 21 |
| M33 | SVG-глифы | нет | 21 |
| M34 | Слои | есть | 8 |
| M35 | Перспектива | есть: слой `Transform3d` (ADR-0437); команды холста отказываются (T17) | 12 |
| M36 | Удержание и повреждения | есть | 11 |
| M37 | Частичный показ | есть: `present_with_damage` (Vulkan с `VK_KHR_incremental_present`, EGL), T6 | 11 |
| M38 | Снимок слоя или сцены из живого окна | нет | 23 |
| M39 | Изоляция паники слоя | нет | 12 |
| M40 | Выход в sRGB, Display P3, scRGB и PQ | частично | 20 |
| M41 | HLG | нет | 20 |
| M42 | Ultra HDR, карта усиления | нет | 20 |
| M43 | Темп и задержка показа | есть | 6 |
| M44 | Режим показа, VRR, разрыв кадра и глубина очереди из приложения | нет | 6 |
| M45 | Растровый поток | частично | 6 |
| M46 | Бэкенды и откаты | есть | 5 |
| M47 | Потеря устройства и поверхности | есть | 3 |
| M48 | Прогрев и кэш конвейеров | частично | 7 |
| M49 | Границы памяти | есть (T13, T35, T41): одна книга памяти (`ADR-0461`), `AppConfig::memory_budget`, допуск `TextureCache`, сверка с счётчиками wgpu <= 5%, 0 созданий текстур и групп привязок на тёплом кадре | 4 |
| M50 | Профиль кадра | есть | 2 |
| M51 | Debug-группы и метки | есть (T5) | 2 |
| M52 | Оверлеи перерисовки, слоёв и повреждений | есть: `DebugOverlays` (`DAMAGE`, `RECORDED`, `LAYER_BOUNDS`, ADR-0459 §4, T14) | 2 |
| M53 | Tracy | есть: фича `tracy` (ADR-0459 §3, T14) | 2 |
| M54 | Золотые кадры | частично | 2 |
| M55 | 3D-сцена внутри 2D-кадра | есть | 24 |

## Аудит подсистем

Аудит 2026-12-16 на `70ca2dced6` прочитал код каждой подсистемы движка, а не только строки
матрицы возможностей. Чтение без сборки и прогона; находки «подтверждено» сверены строкой кода,
остальные помечены «не подтверждено». Вердикт: KEEP (менять нечего), IMPROVE (работает,
улучшение обосновано), REDESIGN (у формы есть предел, который не снять правкой).

| № | Подсистема | Вердикт | Главное | Задача |
|---|---|---|---|---|
| 1 | Архитектура движка | REDESIGN (модули) | 38 пар модулей ссылаются друг на друга; `FramePainter` держит запись и воспроизведение в одной структуре (24 поля); решение в ADR-0458 | T31 |
| 2 | Путь кадра | IMPROVE | три последовательности кадра: окно и захват через `FrameProtocol::run`, внеэкранный слот вручную в `GpuContext::render_slot_at` без `FrameCleanup` | T25 |
| 3 | Граф сцены у движка | IMPROVE | тела `layers/` прочитаны: обход итеративен и исчерпывающ; несбалансированный список сдвигает соседей, ошибка слоя гасит кадр, полный кадр не отсекается | T34 |
| 4 | Запись и воспроизведение | IMPROVE | тела прочитаны: любое вытеснение изображения сбрасывает все записи; мёртвое `attachment_to_root`; создание текстур и групп привязок на тёплом кадре | T35, T13 |
| 5 | Геометрия | IMPROVE | попадание в кэш тесселяции пересобирает 32-байтовые вершины и применяет CTM на CPU на каждом кадре (`record/batches/paths.rs:1112`, `batches.rs:420`); подтверждено направлением 13, а также: пунктир без кэша и сплошной сверх предела молча, абсолютная корзина масштаба в ключе кэша, `f32` за пределом до lyon | T27, T38 |
| 6 | Тесселяция | IMPROVE | пунктир плоский с допуском 0,5 px против 0,1 px у штриха (`tessellator.rs:85,90`), сверх 4096 кусков молча рисуется сплошным; подтверждено направлением 14, а также: readback-тесты T7 не подключены, `Polygon` замыкал ломаную и рисовал отрезки без соединений, точка ширины 0 не рисовалась, повреждение не доходило до кончика митры при пределе выше 4, вершины за `f32` уходили на GPU, шип внутреннего соединения lyon 1.0.22, двойное смешивание полупрозрачного штриха на самопересечении | T27, T45 |
| 7 | SDF | KEEP | каждый прямоугольник считает и скругление, и суперэллипс ради однородного потока; цена не измерена | нет |
| 8 | Сглаживание | IMPROVE | четыре сэмпла на проход с контуром построены (`frame/sample_pass.rs`); не построено вложение размером с прямоугольник частичного кадра | T1 |
| 9 | Краска в состояние конвейера | IMPROVE | см. 10 | T26 |
| 10 | Шейдеры | IMPROVE | математика режимов смешивания в `color_filter.wgsl` и `advanced_blend.wgsl` с двумя разными нумерациями режимов, плюс `blend_state_for`; комментарии называют удалённый маршрут SSAA и несуществующие модули | T26, T23 |
| 11 | Фильтры изображения | IMPROVE | у гауссова прохода нет предела числа отсчётов; морфология режет радиус до 512 в шейдере (`morphology.wgsl:133`), а план повреждения считает по полному | T29 |
| 12 | Текстуры | IMPROVE | `Image::from_ktx2` декодирует уровень 0 в RGBA8 на CPU сразу, сбой декода даёт прозрачное изображение; кэш изображений вытесняет самые большие, а не самые старые, и не считает страницы атласа и копию на CPU | T30, T13 |
| 13 | Ресурсы GPU | REDESIGN | вложения четырёх сэмплов держит кэш `SampleAttachments`, держатель книги памяти (T1 на T13) | T1, T13 |
| 14 | Кэш конвейеров | IMPROVE | число сэмплов прохода удвоит пространство ключей: T1 и T2 планируют вместе | T1, T2 |
| 15 | Память | REDESIGN | у каждого кэша свой бюджет; `reclaim(Critical)` не трогает две полноразмерные удержанные цели окна (подтверждено: `gpu_context.rs:964`); у памяти нет одного владельца | T13 |
| 16 | Расписание кадров | KEEP | сдерживание паники и расчёт исхода сделаны хорошо; `RasterExecutor::service` около 320 строк | T31 |
| 17 | Повреждения | IMPROVE | частичный кадр копирует всю удержанную текстуру и держит вторую (подтверждено: `retained_target.rs:213`), планировщик эту цену не взвешивает | T28 |
| 18 | Композиция слоёв | IMPROVE | оффскрин непрозрачности по клипу, фильтров по вьюпорту; свёртка непрозрачности отказывает под любым клипом, повреждением тоже; альфа 0 рисует оффскрин; `acquire_msaa` в `layers/` | T37, T1, T17 |
| 19 | Цвет | IMPROVE | любой режим, кроме Srgb8, переводит рабочую цель в `Rgba16Float` и удваивает все цели при источниках только sRGB; фон кадра зашит белым (`frame/protocol.rs:26`) | T10, T13 |
| 20 | Текст | KEEP | ADR-0067 обещает неприкосновенность последнего кадра старейшего окна, код защищает только текущий кадр | T23 |
| 21 | Бэкенды | KEEP | понижение лимитов и программный адаптер не сообщаются хосту; причина отказа бэкенда строкой | T32 |
| 22 | Интеграция с платформой | IMPROVE | `DeviceDomain` держит сырые `parking_lot::Mutex`, а запись `docs/gaps.md` о сырых замках не называет `flui-engine` | T23 |
| 23 | Диагностика | IMPROVE | два механизма меток времени GPU (`device/timer.rs`, `device/pass_profiler.rs`), два `tracing`-атрибута на весь движок, Tracy нет | T14 |
| 24 | Ошибки и восстановление | REDESIGN | работа кадра не стоит под окном ошибок, `on_uncaptured_error` только пишет в лог (`gpu_context/rebuild.rs:128`): нехватка памяти GPU даёт `FrameStatus::Presented`, а `run` фиксирует удержанную цель до любой проверки; две классификации ошибки расходятся; таймаут и паника дают один статус `Retry`, но паника несёт свою запись | T24 |

Пересборка устройства проверена: `GpuContext::install` сбрасывает painter, конвейеры, blit,
прогрев, таймеры слотов и внешние текстуры, ни один кэш не держит старое устройство (KEEP).

Утверждение источника аудита «частичный показ и снимок зависят от одной модели ошибок показа,
потолок памяти от одного прохода обслуживания кэшей» верно как зависимость, но ни одной из этих
опор сегодня нет: исход кадра в семи типах, «долг полного кадра» у трёх владельцев
(`ExecutorSlot.full_redraw`, `DamageTracker`, `RasterBase` хоста), обслуживание кэшей в пяти
отдельных проходах. Поэтому T24 и T13 идут раньше задач, которые на них стоят.

### T1. Сглаживание контуров

- **Статус:** код сделан и слит с main в PR #4097; эталоны lavapipe обновлены по прогону CI.
  Очистки фона частичного кадра рисуются отдельным проходом одного сэмпла до первого элемента,
  а не в проходе засева ADR-0469 §2: расхождение записано в `docs/gaps.md`. Прогоны на
  устройствах (тайловые GPU, `path_scene` на Direct3D 12, браузер) в строке паритета
  `a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples`.
- **Что:** код ADR-0454 поверх построенного варианта 1: четыре сэмпла только на проходе, чьи
  прогоны держат тесселированную геометрию, через `RenderTarget::begin_pass`; сэмплы не
  переживают проход (`Clear`, `Discard`, разрешение в конце прохода, засев следующего прохода из
  изображения); вложения в кэше `SampleAttachments` с `TRANSIENT_ATTACHMENT`, держатель книги
  памяти ADR-0461 без своего предела;
  `PipelineKey` без числа сэмплов и пары `One`/`Four` в списках воркера; понижение прохода до
  одного сэмпла; глубина early-Z снова одного сэмпла; тонкие штрихи по §5; закрытие сегмента
  после не-`SrcOver` контура остаётся, а переносимая изоляция рисуется при одном сэмпле (§4);
  закрывает запись «ADR-0454, four samples per pass» в
  `docs/gaps.md`.
- **Проверка:** Confirmation записи: perf-цель `crates/flui-engine/tests/perf.rs` с кадром без
  контуров на счётах `3fbc92e64b`; замер `path_scene` на `3fbc92e64b`, `045982d477` и голове PR;
  таблицы покрытия по оракулу (три дробных уровня, масштаб (1, 3), тонкие штрихи в `Plus`, `DstIn`,
  `Multiply`); 29 режимов с dual-source и без; каждый вид прогона в проходе четырёх сэмплов; засев
  после разрыва; кэш записей; кэш вложений; понижения; строки паритета для тайловых GPU.
- **В долгу:** четыре пары чисел «до» и «после» (design.md, «EC1», «Замер») не записаны.
- **Из аудита:** построенный вариант 1 берёт вложение четырёх сэмплов из пула на каждом кадре
  (`painter.rs:674`), а пул не держит текстуру больше 64 MiB простоя (`texture_pool.rs:13,166`):
  при 3840×2160 RGBA8 (132,7 МБ) и при 2560×1440 в режимах цвета с `Rgba16Float` (118 МБ)
  вложение создаётся и освобождается на каждом кадре, а при 1920×1080 `Rgba16Float` (66,4 МБ)
  помещается и вытесняет из пула всё остальное. Кэш `SampleAttachments` решения записи это снимает;
  perf-сценарий при 3840×2160 держит 0 созданий текстур на тёплом кадре. Число сэмплов прохода
  удваивает пространство ключей конвейеров (у SDF-конвейеров `Samples::Four` зашито,
  `pipelines/unit_quad.rs:163`): T2 считает двойников `One` в своём списке.
- **Ловушка из T13:** кэш `SampleAttachments` заряжает каждое вложение в книгу памяти
  (`MemoryLedger::charge`, класс `Transient` в простое и `Pinned`, пока проход держит его) и
  отвечает `MemoryHolder`, иначе вложения лежат вне бюджета и вне `Critical`; новый
  `MemoryHolderKind::MultisampleAttachments` для него
  → `sample_attachments_are_shared_aged_and_bounded` проверяет заряд, уход по возрасту, по
  порядку книги и по классу `Transient`, а также отказ жёсткого предела.

### T2. Сборка конвейеров вне кадра

- **Что:** замер «до» заново после кода ADR-0454, так как 529 мс и 595 МБ сняты до 4× MSAA, и в
  нём конвейеры четырёх сэмплов, которые ADR-0454 §1 ставит в голову отложенного списка ADR-0420
  (время до первого кадра, память процесса, число конвейеров, разбивка памяти по владельцам);
  предкомпиляция собирает конвейер по полному `PipelineKey`, число сэмплов прохода включено;
  ADR о точке, через которую приложение заранее собирает программу
  (формат, режимы, сетка), о сворачивании режимов смешивания вторым источником (ADR-0420, вариант
  7), о сборке на вебе между кадрами и о готовности по конвейеру и о варианте 4 ADR-0420 (записанные ключи) для конвейеров четырёх сэмплов; затем код.
- **Проверка:** perf-сценарий окна держит `pipeline_builds` на нуле с первого кадра; тест
  программы, переживающей урезание памяти и пересборку устройства; замер «после».
- **Состояние:** код и запись на ветке `engine/pipeline-warmup`. Подтверждение:
  `a_two_source_device_draws_fourteen_modes_with_eight_pipelines`,
  `folded_modes_match_the_coverage_correct_definition` (случай
  `coverage_blend_reads_back_as_specified`), `gradients_read_back_as_specified`,
  `building_every_deferred_pipeline_leaves_none_to_build`,
  `registered_fragment_program_survives_trim_and_device_rebuild`,
  `a_narrower_registration_lets_go_of_what_it_no_longer_draws`,
  `a_set_made_without_a_worker_keeps_a_registered_program_through_a_trim`,
  `a_registration_past_the_bound_is_refused_and_an_unregistration_waits_for_nothing`,
  `step_warmup_drains_deferred_list_in_bounded_slices`,
  `a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline`. Замер `first_frame`
  (Windows 11, RTX 3070 Ti, Direct3D 12, пять холодных процессов): первый захват 18,0–29,3 с до,
  5,8–6,2 с после (ADR-0456, More information). Не сделано: perf-сценарий окна с
  `pipeline_builds` на нуле, память процесса и
  разбивка по владельцам, регистрация программ из `flui-app`; всё это в записи «A frame can still
  build a pipeline» в `docs/gaps.md`.
- **Ловушки:** режим свёрнутого конвейера приходит с рисованием, у фигуры во втором слове
  униформы отсечения, у градиента в битах 8..12 флагов экземпляра → `ClipUniform::for_key` и
  `folded_mode_flags`, их держит `coverage_blend_reads_back_as_specified` и
  `gradients_read_back_as_specified`; голова отложенного списка уходит контексту по одной записи
  → `DeferredPipeline::hands_over_at_once`, держит `building_every_deferred_pipeline_leaves_none_to_build`;
  регистрация ждёт наборы, которые воркер ещё должен, иначе набор, заказанный до неё, придёт без
  программ → `take_owed` в `register_fragment_program`, держит
  `registered_fragment_program_survives_trim_and_device_rebuild`.

### T3. Эллиптические углы

- **Что:** точное расстояние до эллиптического угла в SDF-шейдере экземпляра для четырёх
  независимых радиусов, у заливки, обводки, тени и маски отсечения; строка о приближении
  уходит из записи «The engine's limits its code does not lift yet».
- **Проверка:** readback четырёх разных эллиптических, нулевого и вырожденного углов под
  поворотом и неравномерным масштабом; ошибка против аналитического эллипса не больше 0,5 px.

### T4. Мип-цепочка декодированного изображения

- **Что:** декодированное изображение загружается с мип-уровнями, когда его рисуют с качеством
  Medium или High, генератором `resources/mipmap.rs`; запись «Decoded images upload without
  mipmaps» удаляется.
- **Проверка:** readback полосатого изображения, уменьшенного вчетверо: пробы равны среднему
  полос с точностью 1/255; изображение с Low загружается одним уровнем.

### T5. Debug-группы

- **Что:** `push_debug_group`/`pop_debug_group` по проходам графа рендера и по слоям сцены,
  метка кадра; в release-сборке без фичи групп нет.
- **Проверка:** тест последовательности групп записанных команд (группы вложены, каждая
  закрыта, имя слоя совпадает); размер release-сборки прежний.

### T6. Частичный показ

- **Что:** прямоугольники повреждения кадра уходят в `Queue::present_with_damage`; бэкенд без
  частичного показа их игнорирует; пункт о частичном показе уходит из записи «No present-mode,
  queue-depth, VRR or tearing control».
- **Проверка:** тест на шве показа: переданные прямоугольники равны повреждению кадра, полный
  кадр после изменения размера и после потери поверхности; строка паритета на устройство для
  энергии.
- **Сделано:** `FrameProtocol::run` отвечает `PresentDamage::of_frame` (`frame/present_damage.rs`):
  прямоугольники частичного плана в пикселях устройства, обрезанные по поверхности, или пустой
  список (весь кадр) у полного плана и у частичного, ни один прямоугольник которого не лежит на
  поверхности; `WindowSlot::present` отдаёт их в `Queue::present_with_damage`. wgpu 31 передаёт их
  в `VK_KHR_incremental_present` и `eglSwapBuffersWithDamage`, DX12, Metal, WGL и WebGPU их
  отбрасывают. Возраст изображения цепочки не нужен: кадр пишет изображение целиком (прямой кадр
  или blit удержанной цели), а повреждение считается от прошлого показа. Тест
  `gpu_context::tests::a_window_frame_presents_the_damage_its_plan_redrew`; строка паритета
  `partial-frames-present-their-damage-to-the-compositor` ждёт прогона на Linux и Android
  (повреждение у компоновщика, энергия мигающей каретки).

### T7. Краски dart:ui: размытие маски, предел митры, квадратные точки

- **Что:** ADR о полях `Paint` (`MaskFilter` с четырьмя стилями, предел митры) и о режиме точек;
  размытие маски аналитическое у фигур на SDF, через маску покрытия у контуров; тесселятор читает
  предел митры вместо 4.0.
- **Проверка:** золотые кадры четырёх стилей на фигуре и контуре; число проходов против
  варианта со слоем; readback митры на пределе и за ним; квадратные точки под поворотом.

### T8. Выборка изображения

- **Что:** код ADR-0457: `FilterQuality` и бикубика Митчелла; текстурированная `VertexMesh` с
  индексами `u32`, `VertexMode` (полосы и веера разворачиваются в список при записи) и
  `VertexBlendMode` в `Canvas::draw_vertices`, с переносом всех вызывающих; плитки для
  изображения больше предела текстуры; док `FilterQuality` говорит то, что делает движок.
- **До кода:** ADR-0457 §1 читается заново и решает: выборку при следе, растянутом по одной оси и
  сжатом по другой (бикубика читает только уровень 0); вариант с девятью билинейными отсчётами;
  переиспользование ресемплера Митчелла, который в движке уже есть; отдельные сэмплеры для
  качеств вместо общего `default_sampler`, который читают и составление, и 3D. Решено в
  ADR-0457, варианты 2–5: смешанный след идёт путём `Medium`, бикубика только при увеличении по
  обеим осям (наибольшее сингулярное число меньше `0.999`); шестнадцать `textureLoad`, а не девять
  билинейных; веса Митчелла в общем модуле `cubic.wgsl`, который читают и ресемплер, и выборка
  изображения, без лишнего прохода; `samplers::TRILINEAR_IMAGE` с анизотропией 4 отдельно от
  `samplers::LINEAR`.
- **До кода:** ловушки чтения ADR-0457; каждая держится названным тестом или комментарием:
  - Шестнадцать отсчётов бикубики идут не прямым `textureLoad`, а через
    `load_filtered_premultiplied_texel` (`texture_instanced.wgsl:128-134`): он зажимает координату
    в `original_image_uv` (обрезка источника и запись атласа, иначе край читает соседей) и гонит
    каждый отсчёт через `filterSourceTexel`; сырой `textureLoad` теряет `Image.color` (оттенок,
    матрица, гамма) именно при `High` →
    `bicubic_high_quality_applies_color_filter_per_tap_and_clamps_to_image_bounds`
  - Зажим «rgb не больше alpha» из §1 верен, только если отсчёты премультиплицированы до
    взвешивания (`texture_instanced.wgsl:126-127`); веса на straight-rgb красят край у прозрачного
    соседа, а отрицательные доли Митчелла нужно зажимать в порядке alpha, затем rgb →
    `bicubic_weights_premultiplied_taps_at_a_transparent_edge`
  - Бикубика входит в ветку `source_mode == 3u` вместо ручного чтения 2x2 при следе не больше
    одного текселя (`texture_instanced.wgsl:150-170`); `dpdx`/`dpdy` остаются до первого
    ветвления, иначе naga примет шейдер, а Tint в браузере откажет → комментарий
    `// wgsl-uniformity` у `texture_instanced.wgsl:sampledImage`
  - Цель «`anisotropy_clamp = 4`» в таблице ADR не держится ни одним тестом Confirmation; wgpu
    отвергает `anisotropy_clamp > 1` без `Linear` у увеличения, уменьшения и mip-фильтра и не
    отдаёт предел адаптера, а `external_textures.rs:42` обещает «без анизотропии» →
    `trilinear_sampler_has_anisotropy_four_and_every_other_sampler_keeps_one`
  - Предел текстуры читают два места: рекордер отказывает до кэша
    (`record/batches/images.rs:391-393` логирует и роняет рисование), загрузка в
    `texture_cache.rs:298-303`; подменённый предел плиток читается в обоих, а решение «плитки»
    принимается до `load_image`, иначе тест падает в отказ рекордера →
    `oversized_image_tiles_without_seams`
  - §3 плиткует только `draw_image`; `Shader::Image` и текстурированная сетка с большим
    изображением идут по `replay.rs:543-546` (`Err(_) => return Ok(())`) и 3D по `.ok()`, то есть
    заливка пропадает без лога и счётчика; решить явно (отказ с событием `flui.gpu` или плитки) →
    `textured_mesh_of_an_oversized_image_is_reported_not_dropped_silently`
  - Плитки одного изображения одна запись `TextureCache`: считаются и выселяются вместе, иначе
    `evict_over_budget` (`texture_cache.rs:615-649`, самое большое первым) уберёт одну плитку и
    оставит дыру в кадре → `oversized_image_tiles_are_charged_and_evicted_as_one_entry`
  комментарием:
  - полоса и веер разворачиваются при записи в движке, а `VertexMesh::mode` остаётся в списке
    (его читают равенство и отпечаток, `display_list/payload.rs:167`); развёртка стоит
    `3(n − 2)` индексов, поэтому размер проверяется до развёртки и до копии, а `n < 3` даёт
    ничего; у веера опорная вершина первая, у полосы чётные треугольники с обратным обходом
    → `vertex_modes_draw_as_their_triangle_lists` и
    `a_strip_expansion_past_the_index_limit_is_refused_before_it_is_built`;
  - `u32`-индекс шире прежнего `u16`: индекс не меньше числа вершин отказывается при записи со
    счётом, а не читается из буфера на устройстве, где доступ не зажат
    → `a_vertex_index_past_the_vertex_count_is_refused_at_recording`;
  - `Canvas::draw_vertices` меняет сигнатуру (`canvas/drawing.rs:343`: `u32`, `VertexMode`,
    `VertexBlendMode`), и все вызывающие в рабочем дереве (около 22 мест: движок, примеры,
    бенчмарки, doctest, галерея) переходят тем же изменением, старый вид исчезает; значением
    прежнего поведения служит `Modulate`
    → `rg "draw_vertices\("` не находит старой сигнатуры; комментарий у
    `crates/flui-painting/src/canvas/drawing.rs:Canvas::draw_vertices`;
  - в `DrawOp::Vertices` поле режима входит в отпечаток (`display_list/fingerprint.rs:947`
    сегодня пишет `mesh: _, paint`), хеш и проверку конечности без подстановочных ветвей
    → `two_vertex_draws_that_differ_in_the_blend_mode_have_distinct_fingerprints`;
  - два смешения в одном вызове идут по порядку: режим вершин смешивает цвет вершины
    (приёмник) с шейдером (источник), затем `paint.blend_mode` кладёт результат на холст
    (не-`SrcOver` закрывает сегмент, `record/batches.rs:404-407`); без шейдера и без цветов
    рисуется цвет краски, как сегодня
    → `vertex_blend_mode_combines_colours_with_the_shader` с `Multiply` краски и случаем без
    цветов и шейдера.
- **Проверка:** раздел Confirmation ADR-0457. Тесты: `painter/tests/image_sampling.rs`
  (`bicubic_high_quality_matches_mitchell_weights_and_clamps_premul`,
  `bicubic_high_quality_applies_color_filter_per_tap_and_clamps_to_image_bounds`,
  `bicubic_weights_premultiplied_taps_at_a_transparent_edge`,
  `image_shader_high_quality_matches_mitchell_weights`,
  `oversized_image_tiles_without_seams`,
  `oversized_image_tiles_are_charged_and_evicted_as_one_entry`), `painter/tests/textured_vertices.rs`
  (`textured_vertex_mesh_above_65536_vertices_samples_image`,
  `vertex_modes_draw_as_their_triangle_lists`,
  `vertex_blend_mode_combines_colours_with_the_shader`,
  `textured_mesh_of_an_oversized_image_is_reported_not_dropped_silently`),
  `record/batches/paths.rs` (`a_vertex_index_past_the_vertex_count_is_refused_at_recording`,
  `a_strip_expansion_past_the_index_limit_is_refused_before_it_is_built`,
  `vertex_modes_expand_to_their_triangle_lists`), `pipelines/samplers.rs`
  (`trilinear_sampler_has_anisotropy_four_and_every_other_sampler_keeps_one`), flui-painting
  `two_vertex_draws_that_differ_in_the_blend_mode_have_distinct_fingerprints`.

### T9. Программы с изображениями, программа как фильтр

- **Что:** код ADR-0467: четыре слота `ImageShader` с сэмплерами в группе хоста, блок хоста
  4464 байта, `flui_image(slot, uv)` через `textureSampleLevel`; изображения слотов в `PartialEq`,
  serde и сравнении списка отображения; `FragmentShader::try_image`; `ImageFilter::Program` с
  `Reach` по осям до 256 и вход через `flui_input(offset)`, зажатый по дальности, выход только по
  границам содержимого; проход графа кадра; рост повреждения на дальность и совпадения
  `ImageFilter` в замыкании без подстановочных ветвей; программа как маска по границам маски;
  ключ конвейера и `ProgramDraws` с назначением, сэмплами и форматом; отказ при
  воспроизведении не рисует; `try_f32` и `try_vec4` вместо `with_*`. Фон через ADR-0468 §1.
- **До кода:** ловушки чтения ADR-0467; каждая держится названным тестом или комментарием:
  - значение `FragmentShader` читают не только `PartialEq` и serde: отпечаток записи
    (`display_list/fingerprint.rs:439`, ключ кэша записи), проверка конечности
    (`display_list/finite.rs:273` смотрит только на uniform, а `transform` картинки слота может
    быть NaN) и хеш пула красок (`canvas.rs:479-587`, `hash_shader_bucket`); картинка слота
    входит в каждый из трёх так же, как у `Shader::Image`
    → `two_fragment_shaders_that_differ_in_a_slot_image_have_distinct_fingerprints` и
    `a_fragment_slot_with_a_non_finite_transform_is_refused_at_recording`;
  - проверка naga держит копию пролога хоста (`paint/shader.rs:750-790`, только `flui_host` и
    `flui_uniform`; разрешены лишь глобалы `flui_host`; `is_host_reserved_ident` с 705; на wasm32
    проверка не идёт): `flui_image`, `flui_input`, текстуры и сэмплеры слотов вносятся и в пролог,
    и в список зарезервированных имён, а программа, которая называет текстуру слота и зовёт
    `textureSample` в неоднородном потоке, отказывается (naga пропустит, Tint в браузере нет)
    → `a_program_naming_a_slot_texture_or_sampler_is_refused`;
  - отказ при воспроизведении закрыт, а не открыт: фильтр и маска, чей конвейер не построен или
    чья картинка слота не загрузилась, не рисуют покрытое содержимое и не пропускают его без
    фильтра; ADR-0429 уже опустил проход и составление, поэтому гасится составление, а следующий
    шаг цепочки не читает пустой выход; слот `None` (читает прозрачную 1×1) и слот `Some` с
    незагруженной картинкой (отказ, один счёт `shader_images_missing`) не смешиваются
    → `a_program_filter_whose_pipeline_fails_draws_nothing_not_the_unfiltered_content`;
  - один отображённый вылет читают трое: зажим `flui_input(offset)`, рост повреждения
    (`flui-layer/damage/closure.rs`: каждая ветка `ImageFilter` без `_`, подстановочные арки на
    `:95,151,287,392,487,492,560,625,662`, часть из них не про `ImageFilter`) и входная область
    (выход плюс вылет); вылет 256 при масштабе 8 это 2048 px, и область входа ограничена пределом
    текстуры с типизированным отказом; тест с единичным масштабом и осями вместе не видит
    перепутанных единиц, нужен неравномерный масштаб
    → `program_filter_damage_and_clamp_use_one_mapped_reach_per_axis`;
  - вход читается как прозрачный за содержимым даже тогда, когда целевая текстура больше
    содержимого и в пуле грязная (билинейный отсчёт на краю не смешивает чужие пиксели,
    Flutter#177795)
    → `program_filter_input_past_content_reads_transparent_over_a_dirty_pooled_target`;
  - `uv` нормирован по границам содержимого узла, а не по обрезанному клипом или повреждением
    вспомогательному слою (T37 ужимает его), и `frag_coord` в пространстве узла: частичный кадр
    равен полному для программы, читающей `uv` и `frag_coord`, а не только `flui_input`
    → `program_filter_uv_and_frag_coord_match_between_full_and_partial_frames`;
  - маска с программой: `shader_mask.rs:113` и `:171` (`_ => UnsupportedMaskShader`) пропускают
    `Fragment`, `supported_mask_shader` проверяет и его uniform, и слоты, `source_bounds` строится
    не от рабочего окна (`map_bounds(viewport)`, `:160-165`), а от границ маски; отказ для
    `Shader::Image` остаётся и его читает `executor.rs:1080`
    → `a_program_mask_uv_is_normalised_over_the_mask_bounds`;
  - ключ конвейера программы (`replay.rs:765-835`, `pipelines/fragment_program.rs:318-357`) и
    `ProgramDraws` получают использование, число выборок и формат целей; проход фильтра
    не `is_mesh` и идёт при одной выборке, а целевой формат может быть `Rgba16Float` (ADR-0470):
    программа, подготовленная под другой формат, строится на кадре и это видно по счётчику
    сборок конвейера
    → `a_program_registered_for_another_target_format_builds_on_the_frame`;
  - `ImageFilter::Program` публичен и `ImageFilter` не `non_exhaustive` (`paint/effects.rs:632`):
    `Reach` держит поля закрытыми, строится `try_new`, а serde идёт через `try_from`, иначе
    литерал и `Deserialize` обходят предел 256; `with_f32` и `with_vec4` уходят вместе со всеми
    вызывающими (`git grep "with_f32(\|with_vec4("`: примеры, галерея, документы), а вычисленные
    из анимации uniform, бывшие NaN, теперь возвращают ошибку
    → `a_deserialized_program_filter_with_reach_300_is_refused`;
  - `flui_image` зовёт ту же функцию выборки, что `image_shader.wgsl:134`, не копию: T8 меняет её
    на бикубику, а атлас, `Repeat` и `Decal` на краю `uv_rect` берут одно место
    → `flui_image_matches_an_image_shader_under_every_filter_quality_and_tile_mode`.
- **Проверка:** раздел Confirmation ADR-0467 и все 10 ловушек блока «До кода» пройдены (`flui-painting/tests/fragment_program.rs`, `flui-layer/src/damage/closure.rs`, `flui-engine/src/tests/fragment_program_readback.rs`); золотой кадр на lavapipe остаётся за средой с lavapipe (`LP_NUM_THREADS=1`).

### T10. Цвет источников и дизеринг

- **Что:** код ADR-0470:
  - `Color` держит расширенный диапазон в кодировке sRGB, `Color::display_p3` строит широкий
    цвет, `Color::from_display_p3` с отсечением уходит; читатели каналов, ждущие `0..1`,
    отсекают;
  - декодер читает ICC-профиль и переводит его через `moxcms` (уже в `Cargo.lock` через `image`)
    в рабочую кодировку: в пределах sRGB остаётся RGBA8, иначе `Rgba16Float`; профиль больше
    1 МиБ или отказанный декодируется как sRGB;
  - градиенты дизерингуются упорядоченным 8x8 амплитудой `±0.5/255` без отсечения;
  - `WideGamut` предпочитает 10-битную или FP16 пару `DisplayP3`; белый PQ из отчёта дисплея.
  Затем код ADR-0477: PQ и HLG в рабочей цели относительно белого 203 нит, карта усиления с
  весом по запасу окна там, где изображение читается. Отвергнуто: переключение цели окна по
  содержимому (ADR-0470, вариант 5); цена широкого окна остаётся ценой запроса.
- **До кода:** ловушки чтения ADR-0470 и ADR-0477; каждая держится названным тестом или
  комментарием:
  - каждый читатель каналов `Color`, ждущий `0..1` (`to_rgba8`, HSL, HSV, сравнения с `1.0`),
    отсекает, а `Eq` и `Hash` законны на расширенных значениях →
    `color_extended_range_is_finite_and_hashable`;
  - PNG декодируется `png` напрямую и читает `cICP`; AVIF, HEIF и JPEG XL в сборке нет →
    комментарий у `paint/image_decode.rs:decode_at` и их запись в `docs/gaps.md`;
  - профиль ограничен 1 МиБ до разбора, а `png` 0.18.1 уже раздувает `iCCP` сверх предела →
    `a_refused_profile_decodes_as_srgb`;
  - `MAX_DECODED_IMAGE_BYTES` считается на хранимой глубине, `Rgba16Float` вдвое меньше пикселей →
    `a_float_image_is_bounded_at_its_stored_depth`;
  - 16-битный PNG без профиля или с sRGB остаётся RGBA8, допуск «внутри sRGB» полшага кода
    (`1/510`) → `an_icc_tagged_png_converts_at_decode`;
  - дизеринг не отсекает и сохраняет знак (flutter#157731), не зависит от формата цели, блит не
    дизерингуется → `a_dithered_ramp_tracks_the_exact_ramp`;
  - отпечаток `Paint` (`display_list/fingerprint.rs`) берёт расширенный цвет как есть →
    `paint_fingerprint_distinguishes_extended_colours`;
  - обратная кривая до смешения ломает каждую операцию после рисования, поэтому рабочая цель
    хранит значения относительно белого → `a_translucent_gain_mapped_image_blends_scene_referred`;
  - каждый читатель `Image` в 2D и 3D (текстуры, фильтры, шейдер изображения,
    `base_color_texture` PBR и карточки `CardScene3d`) читает через `image_sample`, а карты
    нормалей и металличности/шероховатости остаются линейными данными →
    `scene3d_materials_and_projective_cards_weight_gain_maps_and_scale_hdr`;
  - `h` кадра и `h` блита одно значение слота → `a_change_of_headroom_drops_the_slots_copies`;
  - паника декодирования карты оставляет основу →
    `a_refused_gain_map_keeps_its_base_when_its_decode_panics`.
- **Проверка:** тесты, названные в разделах подтверждения ADR-0470 и ADR-0477; строки паритета
  для HDR- и P3-дисплеев и устройства Android с Ultra HDR.
- **Построена.** Ловушки ADR-0470 держат: `color_extended_range_is_finite_and_hashable`
  (`color_contract`), `paint_fingerprint_distinguishes_extended_colours` (`recording_contract`),
  `an_icc_tagged_png_converts_at_decode`, `a_refused_profile_decodes_as_srgb`,
  `a_float_image_is_bounded_at_its_stored_depth`, `a_float_image_refuses_a_channel_that_is_not_finite`,
  `a_reduced_icc_tagged_png_converts_at_its_size`, `a_grey_profile_converts_at_decode`,
  `a_float_sky_projects_its_own_radiance`, `an_image_serde_form_carries_its_pixels`
  (`image_profile_contract`), `a_dithered_ramp_tracks_the_exact_ramp`,
  `display_p3_red_keeps_its_gamut_in_a_wide_target`, `a_wide_image_keeps_its_range_on_a_float_target`,
  `a_wide_image_with_a_mip_chain_keeps_its_range`, `wide_backgrounds_that_clip_alike_keep_their_own_3d_surfaces`
  (`tests/hdr_readback.rs`), `wide_gamut_prefers_a_deeper_p3_pair`, `pq_white_follows_the_display`,
  `the_presentation_blit_places_pq_white_at_the_display_white` (`surface/color.rs`),
  `a_float_frame_is_refused_and_keeps_the_previous_image` (`resources/external_textures.rs`),
  `a_spring_keeps_a_display_p3_colour_wide` (`flui-animation`, `animated_value`); комментарий у `paint/image_decode.rs:decode_at` и запись про AVIF, HEIF и
  JPEG XL в `docs/gaps.md`. ADR-0477 держат: `a_pq_image_decodes_relative_to_203_nits`,
  `an_hlg_image_applies_its_ootf`, `a_cicp_tagged_png_converts_at_decode` (`image_hdr_contract`),
  `a_gain_mapped_jpeg_keeps_its_map_and_metadata`, `a_refused_gain_map_keeps_its_base`
  (`image_gain_map_contract`), `a_refused_gain_map_keeps_its_base_when_its_decode_panics`,
  `a_gain_map_past_the_budget_is_refused_before_its_decode` (`paint/image_gain_map.rs`),
  `an_hdr_image_keeps_its_hue_on_an_sdr_window`, `a_gain_map_is_weighted_by_the_headroom`,
  `a_translucent_gain_mapped_image_blends_scene_referred` (`tests/image_range_readback.rs`),
  `a_change_of_headroom_drops_the_slots_copies` (`gpu_context/tests.rs`); `iCCP` раздувает сам
  декодер с пределом 1 МиБ (`a_refused_profile_decodes_as_srgb`). Достроены: заряд изображений,
  карт и параметров в бюджет ADR-0461 (`a_gain_mapped_image_is_charged_its_map`,
  `an_image_range_is_charged_to_its_texture_entry`); чтение карты и `Hdr` (включая широкий охват
  и WBOIT) материалами 3D и карточками `CardScene3d` со сбросом кэша 3D при смене запаса и
  `release`/`restore` (`scene3d_materials_and_projective_cards_weight_gain_maps_and_scale_hdr`,
  `a_change_of_headroom_drops_kept_scene3d_images`,
  `release_and_restore_with_new_headroom_drops_kept_scene3d_images`); передача `PQ`/`HLG` и
  первичные цвета `BT.2020` в `YuvColor`
  (`p010_bt2020_pq_and_hlg_planes_render_to_hdr_and_sdr_targets`); замер времени GPU 1080p
  `Rgba16Float` при `h = 4` (`gain_mapped_vs_plain_image_sampling_gpu_time_at_1080p`, NVIDIA
  GeForce RTX 3070 Ti DX12, медианы по 25 кадрам: 2D 1-tap 560.13 vs 844.80 мкс, +284.67 мкс;
  2D 4-tap bilinear 681.98 vs 1673.22 / 1675.26 мкс, +991.23 / +993.28 мкс; проход `CardScene3d`
  47.10 vs 67.58 мкс, +20.48 мкс). Остаются строки паритета для HDR- и P3-дисплеев и устройства
  Android с Ultra HDR (`docs/gaps.md`).

### T11. Нативные поверхности на каждой платформе

- **Что:** построены все части ADR-0444 §7:
  - кэш GPU-импортов по `SurfaceBufferKey { buffer_id, generation }` в `ExternalTextureRegistry`
    с учётом, старением и вытеснением через `MemoryLedger` (`MemoryHolder`), без удержания
    `SurfaceAccess` в кэше (`cached_imports_reuse_planes_across_buffer_pool_cycles`,
    `cached_4k60_import_hits_stay_sub_millisecond`,
    `prepared_imports_are_stamped_on_begin_draw_and_survive_same_frame_memory_pass`);
  - однократный `tracing::warn!` отказа на пару `(TextureId, SurfaceRefusal)` и устройство со
    сбросом при пересборке устройства
    (`refusal_warning_logs_once_per_texture_and_device_and_resets_on_rebuild`), и учёт
    `sampled`/`refused` по устройству (`mark_sampled_on`/`refuse_on`), чтобы отказ повторного
    импорта после восстановления дошёл до производителя
    (`a_new_device_imports_the_drawn_surface_again`);
  - реальный Windows D3D12 DXGI shared handle readback, отказ по формату/размеру и кэширование
    проверены на Windows RTX 3070 Ti (`a_real_dxgi_shared_handle_is_sampled_and_cached_on_d3d12`,
    `a_handle_that_is_no_dxgi_surface_is_refused_by_the_device`);
  - `IOSurface` на Metal macOS/iOS (`SurfaceMemory::IoSurface`,
    `an_io_surface_of_any_other_shape_is_refused`,
    `a_mach_port_that_is_no_io_surface_is_refused_by_the_device`) и `AHardwareBuffer` RGBA/BGRA
    на Vulkan Android (`SurfaceMemory::AndroidHardwareBuffer`,
    `an_android_buffer_of_any_other_shape_is_refused`); аппаратные прогоны Linux/macOS/iOS/Android
    и DXGI NV12/P010 с D3D11/Media Foundation записаны в `platform-parity.toml` и `docs/gaps.md`.
  Передача (`Sdr`, `Pq`, `Hlg`) и первичные цвета (`Bt601`, `Bt709`, `Bt2020`) `YuvColor`
  построены в `flui-layer` и `texture_yuv.wgsl`
  (`p010_bt2020_pq_and_hlg_planes_render_to_hdr_and_sdr_targets`). Веб остаётся на копии с CPU.
- **Проверка:** `flui-layer` `external_surface` (3/3) и `flui-engine` `external_surface` /
  `external_textures` (23/23) зелёные на Windows RTX 3070 Ti; `parity_document_matches_its_source`
  и `every_gap_id_is_a_gaps_entry` зелёные.

### T12. Снимок слоя и сцены из окна

- **Что:** код ADR-0472: `RasterSender::snapshot` с билетом `SnapshotTicket` на очереди жизненного
  цикла слота; копия удержанного образа отдельной отправкой без кадра, в том числе у скрытого окна;
  `map_async` без ожидания, обратный вызов звонит в дверной звонок исполнителя, срок 2 с;
  запись ответов слота на четыре места рядом с кольцом расчётов; таблица ожидающих билетов у
  хоста приложения; поле `keep_image` запроса кадра; ответ `window.screenshot` с переводом в
  8-битный sRGB. Код флага `CaptureSource::Presented` и абзац спеки flui-driver переписаны на
  ADR-0472, как и запись ADR-0305 о расчётах слота и `ARCHITECTURE.md` движка. Снимок слоя,
  `window.rendered_screenshot` и образы для перетаскивания ждут второй
  записи.
- **До кода:** ловушки чтения ADR-0472; каждая держится названным тестом или комментарием:
  - запрос на входящем ящике слота заменяет прежний того же вида без ответа: только очередь
    жизненного цикла → `a_full_lifecycle_queue_refuses_busy`, `every_ticket_is_answered_once`;
  - ответы в кольце расчётов кадров ломают его глубину 1 или 2 и держат кадры: отдельная запись
    → комментарий у записи ответов в `executor/snapshot.rs`;
  - простаивающий исполнитель паркуется и не опрашивает устройство →
    `an_idle_executor_completes_a_pending_map`;
  - wgpu бросает обратный вызов при `Surface::configure` и оставляет буфер отображённым; буфер не
    возвращается в пул → `a_dropped_map_callback_times_out_and_drops_its_buffer`;
  - отказ при `Detach` пишет хозяин: исполнитель отпускает запись слота непрочитанной →
    `every_ticket_is_answered_once`;
  - образ недействителен после изменения поверхности, а `Restore` его меняет →
    `a_snapshot_without_a_retained_image_is_refused_no_image`;
  - строки копируются блоками, не по байту из отображённой памяти (emilk/egui#9021: задержка
    3–5 с) → комментарий у распаковки строк;
  - обе реализации `RasterBackend` (`GpuContext`, `ScriptedSlots`) получают поведение копии,
    и сценарий `ScriptedSlots` отвечает каждым отказом → `every_ticket_is_answered_once`.
- **Проверка:** тесты раздела подтверждения ADR-0472; строки `platform-parity.toml` для копии на
  Windows, macOS, Linux, Android, iOS и в браузере.

### T13. Одна книга памяти движка: бюджет, один порядок, давление

- **Что:** код ADR-0461, сделано:
  - `resources::memory::MemoryLedger`, простое значение у `GpuResources`; `Charge` без
    освобождения на `Drop`, возврат через `release` или `retire` по серийному номеру отправки,
    сбор в `sweep` в начале такта и после опроса устройства; классы `Pinned`, `Cache`,
    `Transient`, `Retained`; байтовые поля книги устройства и константы держателей ушли,
    удержанная цель и её запасная заряжаются один раз, в класс `Retained`;
  - `DrawTick` книги вместо счётчиков кадров держателей: `RasterBackend::begin_turn` открывает
    ход, первый кадр хода продвигает такт; headless и painter вызывающего раз за кадр;
  - бюджет на кэш и переходный класс: больше из 256 МиБ и `ш × в × b × 12` по показанным окнам,
    или `GpuContext::set_memory_budget` и `HeadlessRenderer::set_memory_budget`; вытеснение
    одним порядком `memory::evict_to` в проходе кадра и на границе куска для кэша путей, с
    `Evicted { bytes }` и пропуском держателя без прогресса;
  - один проход `FramePainter::memory_pass` из `finish_frame` и из `draw_slot` для кадра без
    покраски; `ReclaimMode`, `end_frame_maintenance`, `settle_recording_cache`,
    `reclaim_transient_pools` ушли; простой освобождает переходный класс, `Moderate` ещё кэш до
    половины бюджета, `Critical` оба класса, запасную показанного окна и оба изображения
    скрытого;
  - `flui_foundation::EngineMemory` в `RasterCounters::memory`, `GpuContext::memory()`,
    `HeadlessRenderer::memory()`; `recording_cache_bytes` ушёл;
  - `AppConfig::memory_budget` доходит до `GpuContext::set_memory_budget` через `RasterCommand::SetMemoryBudget` и `RasterBackend::set_memory_budget` (`app_memory_budget_reaches_the_raster_backend_and_the_web_runners_request`);
  - `TextureCache` допускает текстуры и страницы атласа через `MemoryLedger::admit` (`texture_cache_refuses_upload_past_hard_limit_without_corrupting_cache`), вытесняет в `O(N log N)` и освобождает отдельные опустевшие страницы атласа (`an_emptied_atlas_page_is_released_individually_while_another_page_keeps_live_entries`);
  - сверка байт книги с `wgpu` `counters` в пределах 5% (`ledger_gpu_bytes_match_wgpu_internal_counters_within_five_percent`); запись ADR-0461 удалена из `docs/gaps.md`.
- **До кода:** ловушки чтения ADR-0461; каждая держится названным тестом или комментарием:
  - жёсткий допуск по байтам переживает книгу: `DeviceDomain::check_footprint` и `reserve`
    (`device/domain.rs:506-512`) отказывают `DomainError::Budget` по 256 МиБ GPU, и окно 4K
    `Rgba16Float` с целью и запасной упирается в него при бюджете книги выше;
    байтовые поля уходят вместе с отказом по ним, допуск отправок остаётся
    → `a_4k_rgba16float_window_is_admitted_above_the_old_256_mib_prepared_cap`;
  - `Charge` живёт, пока жива память, а не пока жив владелец: `Slot::drop` отдаёт текстуру в
    `retire_after_previous_submissions` (`domain.rs:659`), текстура ранней глубины остаётся в LRU
    на две записи после ухода разрешения `reserve_prepared` (`replay/flush/early_z.rs:48-51,124`);
    заряд едет с объектом в отложенное освобождение и в LRU, иначе сверка с `counters` wgpu
    расходится, а повтор после OOM видит «освобождённое»
    → `a_dropped_target_keeps_its_charge_until_its_submissions_retire`,
    `an_early_z_attachment_stays_charged_while_it_sits_in_its_lru` и
    `a_retired_charge_stays_counted_until_its_submission_completes`;
  - группа привязки держит `TextureView` и этим текстуру, уже вычтенную из книги:
    `ImageBindGroupCache` (`replay/flush.rs:49-95`) ключует `atlas_pages` номером страницы, и
    сброс или рост атласа не снимает группу старой страницы; группа уходит с вытеснением записи
    и со сменой поколения страницы
    → `an_evicted_images_bind_group_does_not_keep_its_texture_alive`;
  - Confirmation требует и «окно, чьи кадры кончаются без повреждений, старит записи», и тик раз
    за ход, который рисует; `render` возвращает `Undrawn::Hidden` до вызова бэкенда
    (`executor.rs:1512-1514`), а проход живёт в `finish_frame` (`painter.rs:251`): решить, чей
    тик и чей проход у кадра без покраски, и закрепить
    → `a_window_whose_frames_end_with_no_damage_still_ages_its_entries`;
  - «0 созданий текстур на тёплом кадре» нечем наблюдать: живые счётчики wgpu гасят
    создание с последующим освобождением, в `GpuWork` нет счёта созданий (есть только
    `scene3d_bind_groups_created`); счёт создания растёт там, где объект делается
    → перенесено в T35, которая заводит этот счёт (`warm_frame_creates_no_textures_or_bind_groups`);
  - второй порядок вытеснения внутри кадра: `PathCache::prepare_insert` и `insert_fresh`
    (`record/path_cache.rs:437-482`) отказывают и вытесняют по своему `max_bytes`, как и
    `RecordingCache::with_budget`; вместе с константой уходит и проверка при вставке, остаётся
    порядок книги на границе куска по всем держателям, без записей текущего хода
    → `the_chunk_hold_evicts_earlier_draws_across_holders_and_keeps_the_frames_paths` и
    `a_frame_of_ten_thousand_distinct_paths_reports_what_it_held_past_the_budget`;
  - бюджет приложения теряется на пути, который строит состояние заново: `bootstrap`,
    `offscreen`, `from_device` (`gpu_context.rs:160-202`), `adopt` и `install_requested`
    (`gpu_context/rebuild.rs:236-264`); значение приложения молча заменяется умолчанием
    → `a_device_rebuild_keeps_the_applications_memory_budget`;
  - состояние после `Critical` между кадрами не доходит до отчёта окна: `take_last_counters`
    (`executor/backend.rs:208`, `gpu_context.rs:1016`) отдаёт снимок следующего кадра, который уже
    заново заполнил кэши; проверка «кэш и переходный класс равны нулю» читает книгу через
    `HeadlessRenderer::memory()` и `GpuContext`, а не `RasterCounters`
    → `critical_is_read_from_the_ledger_not_from_the_next_frames_counters`.
- **После чтения дизайна и кода:** ловушки, которые решение оставляет в силе:
  - кандидат кадра, который упал или раскрутился, уносит свой заряд; заряд лежит в
    `RetainedTarget`, пока кадр рисуется
    → `a_candidate_dropped_without_a_commit_releases_its_charge`;
  - painter, отпущенный паникой или отказом устройства, роняет свою книгу; её место занимает
    `MemoryLedger::survivor`, и контекст подметает её до следующего painter-а
    → `a_failed_or_unwound_frame_leaves_only_what_is_still_held`;
  - проход памяти посреди хода вытесняет записи окна, которое ход ещё не нарисовал
    → `a_turns_memory_pass_runs_once_every_slot_has_drawn`, `an_executor_turn_runs_the_memory_pass`;
  - пропущенный кадр с нулевым снимком обнуляет свёртку
    → `a_skipped_frame_leaves_the_painters_work_to_the_next_report`.
- **Проверка:** раздел Confirmation ADR-0461; кроме тестов ловушек:
  `the_slots_one_turn_draws_share_one_draw_tick`,
  `critical_drops_a_shown_windows_spare_until_a_moderate_notice_or_a_quiet_horizon`,
  `a_window_drawing_under_critical_pressure_makes_one_candidate_not_one_a_frame`,
  `a_detached_window_takes_its_retained_images_out_of_the_ledger`,
  `moderate_leaves_the_cache_at_most_half_the_budget`,
  `a_float_image_is_charged_at_eight_bytes_a_pixel`,
  `a_holder_that_evicts_nothing_leaves_the_order_to_the_others`,
  `a_grown_page_is_freed_whole_only_after_a_draw_that_uses_none_of_its_glyphs`.

### T14. Измерение кадра: кольцо меток, фазы, Tracy, оверлеи

- **Что:** код ADR-0459:
  - `device::timestamps::GpuTimestamps` слота вместо `FrameGpuTimer` и `GpuPassProfiler`:
    раскладка фиксирована при создании, разрешение и копия идут своими командными буферами той
    же отправки, у записи поколение включения, пары с `end <= begin` и нулями отбрасываются;
  - `PhaseClock` кадра и `RasterPhases` с `NotRun`, спаны `info` на `flui.raster`;
  - фича `tracy`: контекст на слот на Vulkan, Direct3D 12 и OpenGL, калибровка без ожидания;
  - `DebugOverlays` (повреждения, записанное, границы слоёв) после закрывающей метки, долг
    прямоугольников экрану, `RasterBackend::set_debug_overlays`, `AppConfig::debug_overlays`.

  `PassTiming`, `HeadlessRenderer::set_pass_profiling` и `take_pass_timings` уходят из
  публичного API; тесты включают проходы через `testing`. Принятие записи переписывает ADR-0388,
  строку `gpu-frame-time` в `platform-parity.toml` и фрагменты `changelog.d`, которые объявляют
  снятый API.
- **До кода:** ловушки чтения ADR-0459; каждая держится названным тестом или комментарием:
  - `tests/warm_frame_allocations.rs` считает запись `FramePainter` и `FrameEncoder`, кадр слота
    и кольцо меток он не проходит, а без адаптера или без `TIMESTAMP_QUERY` проходит вхолостую;
    «0 выделений с включёнными проходами» ему не доказать → новый
    `a_warm_slot_frame_with_the_ring_armed_allocates_nothing_of_its_own` (сначала проверяет, что
    кольцо создано; обратный вызов `map_buffer_on_submit` внутри wgpu-core не считается, как и
    сказано в шапке файла)
  - Фазы пишутся в `RasterCounters` (`flui-foundation`): `AddAssign` и его исчерпывающий тест,
    базовые счета `flui_testing::perf::Baselines` исключают времена фаз так же, как
    `raster_cpu_us`, тесты хоста, обнуляющие `raster_cpu_us`; `NotRun` плюс число остаётся
    числом, `NotRun` плюс `NotRun` остаётся `NotRun`, а не 0 →
    `raster_phases_add_keeps_not_run_distinct_from_zero` и `perf_baselines_ignore_phase_times`
  - `present` измеряется после точки, где `FrameProtocol::run` складывает счётчики, значит нужна
    вторая запись в отчёт кадра; кадр взаймы (`render_immediate`, `WindowFrame::Lent`) и повтор
    показа `NotShown` (`configured_again`) берут свои `PhaseClock`, иначе время одного уходит в
    запись следующего и сумма превышает `raster_cpu_us` →
    `a_lent_frames_phases_do_not_reach_the_next_report`
  - Рисование оверлея стоит в `run` между блитом и отправкой (`frame/protocol.rs`), и `?` на его
    ошибке пропустил бы фиксацию кадра и показ: ошибка оверлея ловится внутри самого рисования,
    пишется в `flui.gpu` и снимает оверлей, кадр фиксируется как без него →
    `an_overlay_that_fails_to_draw_drops_the_overlay_not_the_frame` (отказ конвейера через
    `testing`)
  - `FrameEncoder::untallied` (`frame/encoder.rs:243`) отдаёт сырой кодировщик, но конвейер
    оверлея строится не в обход шва ADR-0456 §5: ключ закрыт, а у конвейера есть вариант на
    формат и преобразование показываемого образа (HDR, формат не рабочий, `blit`), без вариантов
    оверлей выходит не того цвета или падает на валидации →
    `overlay_draws_on_an_hdr_and_a_non_working_format_target`
  - `set_debug_overlays` «должен кадр», но долг без побудки не исполнится: `FramePlan::Skip`
    возвращается до захвата образа (`surface/slot.rs:510-512`), прямоугольники оверлея обязаны
    входить в повреждение, которое читает план, а не только в подсказку `PresentDamage`, а выше
    `Region::MAX` они расширяются до всей поверхности; смена флагов на простаивающем окне
    просит у хоста кадр → `setting_debug_overlays_on_an_idle_window_requests_a_frame`
  - Золотой кадр `Damage` не снять через `HeadlessRenderer::render_scene`: у него нет области
    повреждения; он идёт на оконном слоте со сценарным захватом образа (там читается
    `presented_damage`) → `damage_overlay_golden_runs_on_a_scripted_window_slot`
  - Код проходов в кольце вызывается только под `tracy` и `testing`: в сборке по умолчанию под
    `clippy --all-targets -D warnings` это `dead_code` или `pub` без вызывающего; закрывать
    `cfg(any(feature = "tracy", feature = "testing"))` и проверять три конфигурации →
    комментарий у `device/timestamps.rs:arm_pass_scopes`
  - Зависимость `tracy-client` стоит в `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`,
    а каждое использование под `cfg(all(feature = "tracy", not(target_arch = "wasm32")))`:
    `cargo check --all-features --target wasm32-unknown-unknown -p flui-engine` не должен
    тянуть C++-клиент → комментарий у фичи `tracy` в `crates/flui-engine/Cargo.toml`
- **Проверка:** раздел Confirmation ADR-0459. Прогоны Apple, драйвера wgpu 6406 и Tracy на
  Vulkan и Direct3D 12 становятся строками `platform-parity.toml`.
- **Состояние:** сделана (§1–§4 построены, ADR-0459 выполнен, запись ADR-0459 §4 удалена из
  `docs/gaps.md`). Все девять ловушек держатся на `HEAD`:
  `a_warm_slot_frame_with_the_ring_armed_allocates_nothing_of_its_own`,
  `raster_phases_add_keeps_not_run_distinct_from_zero`, `perf_baselines_ignore_phase_times`,
  `a_lent_frames_phases_do_not_reach_the_next_report`,
  `an_overlay_that_fails_to_draw_drops_the_overlay_not_the_frame`,
  `overlay_draws_on_an_hdr_and_a_non_working_format_target`,
  `setting_debug_overlays_on_an_idle_window_requests_a_frame`,
  `damage_overlay_golden_runs_on_a_scripted_window_slot`, комментарий у
  `device/timestamps.rs:arm_pass_scopes` и комментарий у фичи `tracy` в `Cargo.toml`.

### T15. Золотые кадры каждого вида

- **Что:** кадры изображений, фильтров, цветовых фильтров, масок шейдером, штрихов и пунктиров,
  градиентов Oklab, кадра с повреждением и бэкенда GL; тест, который сверяет список вариантов
  команд и видов слоя с кадрами. Тест падает на варианте без кадра, поэтому T9, T16 и T17 пишут
  кадр своего варианта сами, и T15 не ждёт их.
- **Проверка:** этот тест; запись «The engine's goldens hold on one adapter, and cover part of
  the engine» теряет пункт о покрытии.

### T16. Цепочка фильтров фона

- **Что:** код ADR-0468: фон принимает любой `ImageFilter` слоя; `backdrop::Geometry::plan` при
  понижении и воспроизведении идёт по цепочке назад через `required_input` каждого шага и режет
  по `min(viewport, backing)`, копия одна; каждый шаг есть стадия `Filter`; шаг `Transform` меняет
  отображение следующих шагов на фоне и в `flatten_compose`; `BackdropEffect`, `blur_effect` и
  `resample_effect` уходят; документ `RenderBackdropFilter` и тест
  `competing_effect_errors_and_limits_recover` переписаны. Размытие под поворотом остаётся
  отказом до кода ADR-0447 §5. Маска шейдером с изображением и программой: T9.
- **До кода:** ловушки чтения ADR-0468; каждая держится названным тестом или комментарием:
  - четверть оборота и проверка точности живут в `blur_effect` (`painter/backdrop.rs:158-200`:
    `axis_roundoff`, обмен осей сигмы, упаковка в `f32` с отказом при `> 1_048_576.0` и при
    потере ненулевой сигмы); уходя с `BackdropEffect`, они переезжают в отображение шага, а не
    пропадают: `quarter_turn_backdrops_match_baked_axes` остаётся, отказ косого поворота
    (`tests/layer_effect/backdrop_rotation.rs:68-74`) остаётся и для цепочки, где поворот даёт
    шаг `Transform` перед размытием
    → `a_blur_after_a_rotating_transform_step_is_refused_not_axis_snapped`;
  - морфология (`Dilate`, `Erode`) на фоне теперь принимается, а типизированного правила под
    поворотом и сдвигом у неё нет (отказ вычислялся тем, что всякая морфология отказывалась):
    до формул ADR-0447 §5 она отказывается там же, где размытие
    → `a_backdrop_morphology_under_a_turn_is_refused_like_a_blur`;
  - `flatten_compose` (`layers/dispatcher.rs:316-386`) сегодня отображает каждый шаг одной
    матрицей слоя; исправление по §1 двигает вывод цепочек слоя с `Transform` перед размытием, и
    каждый тест, где это стоит, ищется и переписывается с причиной в `## Preflight` (прежнее
    ожидание было неверным), а не подгоняется
    → `compose_transform_then_blur_blurs_by_the_composed_scale_on_the_layer_path`;
  - проверка фильтра остаётся на записи (`painter/backdrop.rs:38,79-96`, `RecordError::Backdrop`)
    и повторяется на воспроизведении, потому что опора `min(viewport, backing)` узнаётся только
    там; запись не планирует прямоугольник чтения, и изменение размера не копирует за
    изображение
    → `layer_effect.rs:1460-1467` с цепочкой из двух шагов (строка Confirmation);
  - цепочка разбирается назад по `required_input`, и пользователь задаёт её длину: у `Compose`
    нужен предел шагов и вложенности, а рост прямоугольника сводится с неконечной суммой к
    типизированному отказу, а не к `INFINITY` в размере копии
    → `a_backdrop_compose_past_the_step_limit_is_refused_before_planning`;
  - отказ по сэмплингу `Transform` (`ResampleFilter::from_sampling`, `backdrop.rs:206`), по
    формату поверхности (`:73-83`) и по неконечной длине остаются полами хоста под
    `UnsupportedBackdropFilter`; `competing_effect_errors_and_limits_recover`
    (`tests/layer_effect.rs:632-667`) берёт один из них (неконечная сигма), порядок «первая
    ошибка по времени» сохранён, а `rg "Gaussian blur or a transform" crates` пуст
    → `competing_effect_errors_and_limits_recover`;
  - копия одна: каждый шаг цепочки это `Filter` стадия со своей промежуточной целью, а снимок
    группы (`captured_group_clip`, `backdrop.rs:100`) и `region_pass` не умножаются на шаги
    → `a_backdrop_chain_records_one_copy` (счёт копий `GpuWork`).
- **Проверка:** раздел Confirmation ADR-0468; фильтр с отрицательными лепестками держит альфу в
  0..=1; золотой кадр каждого нового варианта (тест T15).
- **Сделано:** `record::filter_chain::lower` понижает цепочку для слоя и фона
  (`flatten_compose`, `BackdropEffect`, `blur_effect`, `resample_effect` удалены), длину шага
  проверяет `filter_chain::stated_length`, правило одиночного фильтра слоя; у морфологии
  радиус по осям (`ImageFilterPass::Morph { radius: [f32; 2] }`); `painter/backdrop/plan.rs`
  планирует копию и кадры шагов; `filters::chain::apply`, `graph::frame::pass_target_sizes` и
  `graph::frame::chain_cost` общие у слоя и фона; замыкание повреждения `flui-layer`
  (`backdrop_reach`, `footprint`, `device_spread`) берёт длины после шагов `Transform`, у
  размытия и у морфологии.
  Тесты: `a_backdrop_chain_equals_the_layer_chain`, `a_backdrop_chain_records_one_copy`,
  `a_backdrop_chain_matches_its_f64_oracle` (тождество, `scale(2, 0.5)`, поворот с равным
  масштабом, морфология с неравными радиусами под `scale(2, 0.5)` и под четвертью оборота
  `scale(3, 1)`; матрица с отрицательными лепестками, альфа зажата в 0..=1 с обеих сторон),
  `moving_steps_draw_on_the_backdrop_as_on_the_layer`,
  `a_flooding_step_after_an_empty_transform_still_draws`,
  `a_backdrop_chain_reduces_only_its_last_blur`, `only_the_last_step_of_a_chain_ends_reduced`,
  `a_backdrop_chain_whose_reads_sum_past_the_frame_range_is_refused`,
  `a_blur_after_a_magnifier_blurs_by_the_magnified_sigma` (оба пути),
  `compose_transform_then_blur_blurs_by_the_composed_scale_on_the_layer_path`,
  `transform_steps_compose_lengths_in_their_order`,
  `a_kernel_takes_each_axis_of_its_lengths_map`,
  `a_kernel_after_a_magnifier_spreads_by_the_magnified_lengths` (`flui-layer`),
  `a_blur_after_a_rotating_transform_step_is_refused_not_axis_snapped`,
  `a_morphology_under_a_turn_is_refused_like_a_blur`, `a_kernel_under_a_shear_is_refused`,
  `a_backdrop_morphology_under_a_turn_is_refused_like_a_blur`,
  `a_chain_past_its_bounds_or_with_a_nonfinite_length_is_refused`,
  `a_composed_length_is_held_to_the_lone_filters_rule`,
  `a_device_length_packing_loses_is_refused`,
  `a_backdrop_compose_past_the_step_limit_is_refused_before_planning`,
  `backdrop_resize_attachment_coordinates` (лишняя цепочка `Compose(Matrix, Blur)`),
  `competing_effect_errors_and_limits_recover` (неконечная сигма),
  `quarter_turn_backdrops_match_baked_axes`. Нового варианта `DrawOp` или слоя нет, золотой
  кадр не добавлен; `backdrop_blur.png` не сдвинут (одношаговый фон рисуется как прежде).

### T17. Перспектива в командах холста: отказ при записи

- **Что:** код ADR-0465: `Matrix4::has_perspective_row` в `flui-foundation`, его вызов из
  `PlaneMap::of`; холст держит одно поле `transform_refusal: Option<TransformRefusal>`
  (`NonFinite`, `Perspective`) вместо `ctm_finite`, и операция под ним отказывается
  `finite::replacement` со счётом по причине `RefusalReason::Perspective` (`NonFiniteOps` стал
  `RefusedOps`, `DisplayList::non_finite` стал `DisplayList::refused`); `FramePainter::transform`
  с `debug_assert!` и за ним `FramePainter::concat_command`; документация `Canvas::transform` указывает на слой
  `Transform3d`; запись `docs/gaps.md` о перспективе в командах холста переписана под правило
  отказа при записи и названа по тому, что в ней осталось.
- **Цели:**

  | Цель | Планка | Тест |
  |---|---|---|
  | какие команды отказываются | каждая операция под конечной матрицей с перспективной строкой, какой бы операцией преобразования эта матрица ни получена: рисование, `Color` и `Paint` выпадают, клип любого `ClipOp` становится пустым пересечением, `SaveLayer` открывается без границ с прозрачной `SrcOver`; `Save`, `Restore`, `RestoreLayer` остаются и не считаются; операция с неконечным значением под камерой считается как перспектива; после `restore` и при повороте вокруг Y без камеры операция пишется | `a_canvas_op_under_a_perspective_row_is_refused_by_its_kind`, `every_transform_operation_that_leaves_a_perspective_row_refuses_the_next_op`, `a_non_finite_op_under_a_perspective_row_counts_under_perspective`, `a_color_fill_under_a_perspective_row_is_refused_by_its_kind`, `a_difference_clip_under_a_perspective_row_hides_what_follows_until_restore`, `a_save_layer_under_a_perspective_row_composites_nothing` |
  | что видит автор | счёт `DisplayList::refused().perspective`, по одному на отказ, отдельно от `transform` и `geometry`, и одно предупреждение `Canvas::finish` | те же ряды, `a_decoration_refused_under_a_perspective_row_counts_one_refusal`, `refused_ops_count_a_perspective_refusal_in_every_reader` |
  | что рисуется вместо | ничего на месте операции, остальной кадр рисуется, слой с `Src` не стирает пиксели под собой | `a_canvas_transform_with_a_perspective_row_drops_only_its_draws`, `a_save_layer_under_a_perspective_row_with_a_destructive_blend_leaves_its_clip` |

- **Сделано:** ловушки ниже держатся названными тестами на `HEAD`; ряды
  `perspective_refusal_contract` в `crates/flui-painting/tests/perspective_refusal.rs`.
- **До кода:** ловушки чтения ADR-0465; каждая держится названным тестом или комментарием:
  - признак перспективы не липкий, в отличие от `ctm_finite`: тот только гаснет
    (`self.ctm_finite && …`, `canvas/transform.rs:19-60`), а перспектива уходит после
    `camera * camera.inverse()`; признак пересчитывается из матрицы после каждой операции, лежит
    в `CanvasState` (`canvas/state.rs:20,37,67,135`: `save`, `save_layer`, `restore`) и
    сбрасывается в `take_recording` и `reset` (`canvas.rs:294,379`); решено одним полем
    `transform_refusal`, которое каждая операция преобразования читает из произведения
    → `a_perspective_flag_follows_the_matrix_through_save_restore_and_cancellation` и
    `every_transform_operation_that_leaves_a_perspective_row_refuses_the_next_op`;
  - замена и метка отказанной операции пишутся под `IDENTITY`: `match reason` в `record_parts`
    (`display_list.rs:383-405`) выбирает преобразование для двух причин, у третьей он положил бы
    матрицу с камерой в `transforms`, и `account` прочёл бы её; `Transform` проверяется раньше
    `Perspective` (`has_perspective_row` говорит о конечной матрице), `debug_assert_eq!` на
    `display_list.rs:382` обобщается на оба признака
    → `refused_ops_under_a_perspective_row_are_recorded_under_the_identity` и
    `a_non_finite_op_under_a_perspective_row_counts_under_perspective`;
  - `SaveLayer` отказывается слоем без границ (`finite.rs:97-110`), и его `RestoreLayer`
    составит весь клип с режимом краски: `Src` или `Clear` над пустым слоем стирает область,
    чего старый коллапс (границы в точку) не делал; решено: под перспективой замена берёт
    прозрачную `SrcOver` вместо краски слоя, метки `Save`, `Restore`, `RestoreLayer` остаются
    парами и не считаются
    → `a_save_layer_under_a_perspective_row_with_a_destructive_blend_leaves_its_clip` (движок,
    чтение пикселей) и `a_save_layer_under_a_perspective_row_composites_nothing` (запись);
  - у нового счёта читатели `NonFiniteOps`: `is_empty` и `saturating_add` (`finite.rs:34-47`,
    `append` и `append_isolated` на `display_list.rs:468,517,542`), `record_into`
    (`canvas.rs:321`), предупреждение `report_finished` (`canvas.rs:344`) и
    `scene3d/scene.rs:274,840`,
    где `list.non_finite().is_empty()` решает «конечна» ли картинка поверхности: список с одним
    отказом перспективы стал бы неконечным целиком; решено: `is_empty`, `append`,
    `append_isolated`, `record_into` и предупреждение считают каждый отказ, а поверхность читает
    `RefusedOps::non_finite()`, где перспективы нет
    → `refused_ops_count_a_perspective_refusal_in_every_reader`;
  - `has_perspective_row` равен `PlaneMap::of` буквально (`record/plane_map.rs:26-60`: `m[3] == 0`,
    `m[7] == 0`, `m[15] > 0`, без эпсилон; `m[2]`, `m[6]`, `m[11]` и `m[15] != 1` аффинны), а не
    трём копиям с эпсилон и `m[15] != 1` (`display_list/command_ops.rs:103`,
    `flui-layer/damage/closure.rs:577`, `painter/layer.rs:38`): они считают границы слоя и
    остаются; остаток `1e-17` после `camera * inverse` тоже перспектива
    → `plane_map_and_has_perspective_row_read_the_w_row_over_edge_matrices` (`m[15]` 2, 0, -1;
    `m[3]` `1e-17`; NaN; `m[11] != 0`; поворот вокруг Y без камеры; каждый ряд со своим ответом и
    строкой `w`, прочитанной из массива) и
    `has_perspective_row_reads_the_w_row_of_a_finite_matrix` в `flui-foundation`;
  - клип под камерой заменяется `ClipRect::ZERO` с `Intersect` независимо от `clip_op`
    (`finite.rs:77-86`): для `ClipOp::Difference` «пустая вырезка» читается как «ничего не
    клипует»; оставить, как у коллапса (скрыто всё до `restore`), с сохранённым `clip_behavior`
    → `a_difference_clip_under_a_perspective_row_hides_what_follows_until_restore`;
  - `DrawOp::Color` и `DrawOp::Paint` не читают матрицу (`finite.rs:117-140`, ветка `Omitted`),
    а старый движок рисовал их под камерой: заливка клипа теперь пропадает, это решение, а не
    случайность; третья строка таблицы Confirmation
    → `a_color_fill_under_a_perspective_row_is_refused_by_its_kind`;
  - `refuse_non_finite_draw(ctm_finite)` (`display_list.rs:412`; восемь вызовов в
    `styling/box_decoration_paint.rs:457-593`) знает только `ctm_finite`: отказ геометрии под
    камерой считается `Geometry`, и счёт зависит от пути отказа; передавать то же состояние, что
    `record_parts`
    → `a_decoration_refused_under_a_perspective_row_counts_one_refusal`;
  - проективная ветка движка с `debug_assert!` падает на каждом списке, собранном без `Canvas`:
    на тесте `a_canvas_transform_with_a_perspective_row_drops_only_its_draws`
    (`tests/projective_layer_readback.rs:217`) и на любом движковом тесте с такой матрицей;
    `collapse()` (`painter/projective.rs:44`) остаётся для списка из serde; проверено: у
    `DisplayList` нет десериализатора, а `record` у него `pub(crate)`, так что список собирает
    только холст, и тест вызывает `FramePainter::transform` с такой матрицей напрямую; ветка за
    проверкой вынесена в `FramePainter::concat_command`, чтобы её проходил тест любого профиля
    → `a_command_matrix_with_a_perspective_row_stops_a_debug_build` (`#[should_panic]` в debug) и
    `a_command_matrix_with_a_perspective_row_draws_nothing_past_the_debug_check` (пустой порядок
    рисования);
  - документ `FramePainter::transform` («collapses the transform») и `Canvas::transform` переписаны
    на правило отказа при записи, со ссылкой на `Transform3d` → комментарий у
    `crates/flui-engine/src/painter/projective.rs:FramePainter::transform` и
    `crates/flui-painting/src/canvas/transform.rs:Canvas::transform`.
- **Проверка:** раздел Confirmation ADR-0465.

### T18. Изоляция паники слоя

- **Что:** код ADR-0478. Узел, чья покраска паникует, ловится `flui_foundation::panic::catch`;
  кадр заливает его прямоугольник цветом `flui_rendering::error::error_fill()` (константы
  `RenderErrorBox` переезжают в `flui-rendering`) и не рисует его поддерево; пустой порядок детей
  узла убирает поддерево из проверки попадания, семантика не посещает его детей. Узел отравлен в
  своей таблице `PaintPoison` (`pipeline/owner/paint_poison.rs`), которую пишет только проход
  покраски, и красится снова только по своей отметке, раскладке или обновлению композитного
  слоя. Паника обновления слоя возвращает «перекрасить», и перекраска границы обходит пойманный
  узел по множеству прохода. Проход покраски больше не возвращает ошибок, `PoisonPhase` удалён,
  `RenderError::Poisoned { render_object }` остаётся паникой раскладки. Первая паника серии
  доходит через `PipelineOwner::take_paint_panics` (не больше 16) до
  `FrameFailureKind::PaintPanic` (`Contained`) и `LogEntryKind::PaintPanic`; свидетели первого
  монтирования валят открытие окна на ней; `HeadlessHost`, `Tester` и `RenderTester` поднимают
  невзятую. В том же PR записи из раздела Confirmation ADR-0478 переписываются или получают
  `Superseded-by:`, тесты из того же раздела переходят на новые драйверы. Запись движка паник не
  изолирует (ADR-0463 §2).
- **До кода:** ловушки чтения ADR-0478; каждая держится названным тестом или комментарием:
  - пропуск отравленного узла стоит до снятия его флагов: узел сохраняет `NEEDS_PAINT`, и его же
    следующая отметка отказывает себе по правилу идемпотентности (`scheduler.rs:426`); флаги
    снимаются и обновление слоя записывается потреблённым (`paint.rs:870-899`) до решения
    → `a_poisoned_node_retries_on_each_own_invalidation` и комментарий у пропуска в
    `paint_subtree_impl`;
  - повтор по одному `needs_paint`: отметка потомка ставит его каждому узлу до границы, а
    перекраска соседа обходит каждый встроенный узел, и узел паникует каждый кадр
    → `a_descendants_mark_does_not_retry_a_poisoned_node`,
    `a_poisoned_node_is_skipped_when_a_sibling_repaints_its_boundary`;
  - источник отметки, который поставит `NEEDS_PAINT` без `PAINT_CHANGED`, оставит узел
    пропущенным после его изменения; сейчас все идут через `commit_needs_paint`
    (`invalidation.rs:209`, `compositing.rs:104`, `layout.rs:127,306,340,376,786`,
    `scheduler.rs:630`, `PipelineOwner::mark_needs_paint` из `relocation.rs:468`)
    → строки `a_poisoned_node_retries_on_each_own_invalidation`;
  - отчёт на каждое отравление, а не на серию: узел, которого анимация или раскладка поднимает
    каждый кадр, шлёт отчёт каждый кадр; признак отчёта снимает только успешная покраска
    → `a_node_marked_every_frame_reports_its_panic_once`, `a_recovered_node_reports_its_next_panic`;
  - таблицу покраски читает раскладка (`layout.rs:177`, `subtree_arena.rs:1005`, `query.rs:280`,
    `note_success` в `query.rs:335`): узел без сбоя раскладки получает подставной размер
    → `a_paint_poisoned_node_still_lays_out`;
  - проход читает отравление только из таблицы владельца, а не из своего множества: узел,
    который проход обслуживает дважды (перекраска после обновления слоя, граница, отданная
    назад, граница после перекраски кадра), красится и сообщается дважды
    → `a_contained_panic_leaves_the_walk_balanced` (покраска один раз за проход);
  - паника обновления слоя возвращает «оставить как есть» (`None` у `refresh_boundary`): узел
    виден с эффектами, которые паниковали, флаг второй цели не снят и отказывает её отметкам
    (`scheduler.rs:590`)
    → `a_layer_update_panic_repaints_the_boundary_without_the_node`;
  - отчёт едет в исходе кадра, а не в очереди владельца: раскрутка сегмента Tail или Scene
    после покраски теряет его, а отравление уже зафиксировано
    → `a_paint_panic_is_reported_when_the_frame_unwinds_after_paint`;
  - пропущенный узел не пишет свой порядок детей, а отсутствие записи значит «нарисованы все»
    (`paint/child_order.rs:69-81`): указатель попадает в невидимых потомков
    → `a_hole_hits_only_its_node`;
  - вход в таблицу и выход из неё не отмечают семантику, и поддерево остаётся в дереве
    доступности или не возвращается после восстановления
    → `a_hole_leaves_its_subtree_out_of_semantics`;
  - очередь отчётов без предела: 10 000 паникующих узлов дают 10 000 текстов
    → `paint_panic_reports_are_bounded_per_take`;
  - текст полезной нагрузки переживает выборку под `FrameFailureDetail::Redacted`
    → `a_paint_panic_report_keeps_its_text_under_verbatim_only` (строки `Verbatim` и `Redacted`
    в рантайме, где политика применяется);
  - свидетели первого монтирования сопоставляют только `RecoveredPanic`, и окно с паникой
    покраски на первом кадре открывается на одном хосте и падает на другом
    → `a_window_whose_first_frame_paint_panics_fails_its_open` на `flui-app` и `flui-testing`;
  - тестовый хост поднимает только `FrameDropped`, и тест проходит с дырой в кадре
    → `a_paint_panic_fails_the_test_unless_taken`;
  - заливка для сливера в обратном направлении оси стоит не с той стороны
    → строки сливера в `a_paint_panic_fills_its_box_and_presents_the_frame`;
  - куски записи заливки переиспользуются как куски узла после восстановления
    → `a_recovered_node_reports_its_next_panic` (кадр после успеха без заливки);
  - набор тестов отката ADR-0258 §6 теряет драйвер и проходит впустую, когда кадр больше не
    падает: новый драйвер (паника в сегменте Tail или Scene) роняет каждую попытку без новой
    отметки, и тесты проверяют рост серии
    → `a_repeating_frame_failure_backs_off_but_keeps_retrying` и комментарий у
    драйвера в `crates/flui-testing/tests/headless_host.rs`;
  - тесты проваленного прохода роняют его паникой подписчика после фиксации и не проверяют
    ничего из отказа
    → `a_pass_that_unwinds_does_not_downgrade_a_real_repaint_to_an_update` и соседи проверяют, что
    очередь покраски сохранилась.
- **Сделано:** тесты таблицы Targets ADR-0478 (имена разрешаются на `HEAD`), сценарий
  `a_counter_beside_a_panicking_painter_keeps_updating`; записи раздела Confirmation переписаны
  под новое правило. Заливка проверяется в той сборке, где идёт тест: `error_fill()` выбирает
  цвет по `debug_assertions`, и строки отладочной и релизной заливки в одном прогоне не сойдутся.
- **Проверка:** таблица Targets ADR-0478 и сценарий `flui-testing` с паникующим художником
  рядом со счётчиком, который анимируется дальше, а тест берёт один отчёт; файлы
  `crates/flui-rendering/perf/baseline/` без поднятых чисел
  (`perf_scaling_a_repaint_inside_a_boundary_costs_the_same_on_any_tree_size`,
  `perf_the_first_frame_of_1000_rows`).

### T19. Режим показа от приложения и растровый поток хостов

- **Что:** код ADR-0462: `SwapMode` (`Paced`, `Adaptive`, `Newest`, `Tearing`), `PresentGrant` и
  `PresentedMode` в корне `flui_foundation`; разрешение в слоте по `FramePacing`, предложенным
  режимам и периоду обновления, со спуском по строке при отказе конфигурации, названном в ошибке
  режимом; `AppConfig::swap_mode`, `SlotConfig::swap_mode`, копия веб-раннера,
  `RasterBackend::set_swap_mode`; выдача в расчёте кадра (`FrameOutcome::grant`),
  `FrameRequest::present_grant` и `WindowHandle::present_grant`;
  пейсер по сроку обновления у хоста для `Mailbox` и `Immediate` на окне с темпом дисплея.
  Отдельно прогон темпа двух окон на Windows и macOS, по которому `desktop_placement` переводит
  хост на растровый поток (цель EC18); прогоны, которых требует `docs/gaps.md` до перевода хоста:
  на Windows `OwnerWait`, обслуживающий сообщения DXGI при прикреплении, откреплении и смене
  размера; на macOS и iOS `CAMetalLayer`, показанный из растрового потока; на Android
  `ANativeWindow`, отпущенный и восстановленный.
- **До кода:** ловушки чтения ADR-0462; каждая держится названным тестом или комментарием:
  - слот настраивает поверхность в четырёх местах, и режим выбирает только `configure`:
    `resize` и `set_frame_latency` строят конфигурацию сами (`surface/slot.rs:245,389,651`), а
    `release` и `rebuild` (`slot.rs:281,327`) сбрасывают её; спуск по строке «до конца жизни
    слота» и выданный режим проходят через все четыре, иначе изменение размера возвращает
    отказавший `Immediate` или `Fifo` по умолчанию
    → `a_fallen_mode_survives_resize_latency_change_release_and_rebuild`;
  - `PresentGrant::requested` читается из запроса слота, а не из `Configured`:
    `set_swap_mode`, чей режим разрешается в тот же, не перенастраивает поверхность (WebGPU
    выдаёт `Fifo` на всё, Wayland `Mailbox` на `Newest` и `Paced`), и копия в настроенном
    состоянии продолжает называть прежний запрос; приложение, ждущее своего запроса, не отличит
    «не применён» от «понижен»
    → `set_swap_mode_that_resolves_to_the_same_mode_still_updates_requested`;
  - отказ настройки или показа под `Immediate` не должен стать ошибкой кадра: ошибка Direct3D 12
    или Vulkan при настройке или показе может прийти через окно ошибок ADR-0460 как
    `Validation`, и серия `FaultStreak` дойдёт до `DeviceLost` там, где слот должен упасть на
    строку ниже; настройка идёт вне `begin_frame_scope` кадра или ошибка отделяется до окна
    → `a_configure_failure_under_immediate_falls_back_and_does_not_advance_the_fault_streak`;
  - `AppConfig::swap_mode` компилируется со значением по умолчанию в каждом месте, которое его
    не задаёт: `SlotConfig` при прикреплении (`raster_host/slot_lifecycle.rs:97`), копия веб-
    раннера (`runner/web.rs:187,258,464,509`) и `set_swap_mode` при смене; пропущенный путь
    молча теряет настройку, и ни один тест на `HeadlessHost` его не видит
    → `app_swap_mode_reaches_the_desktop_slot_and_the_request_the_web_runner_keeps`,
    `a_window_attached_through_the_context_resolves_its_swap_mode_against_its_pacing`;
  - потерянная или устаревшая поверхность под `Immediate` не отказ режима: отказ только в ошибке,
    назвавшей режим, иначе слот навсегда теряет режим после первой потери поверхности
    → `a_surface_lost_under_immediate_keeps_immediate_after_recovery`,
    `only_an_error_naming_the_present_mode_refuses_it`;
  - срок обновления после показа без ожидания взводится только пока окно хочет кадр и до
    показа первого кадра окна, иначе неподвижное окно гоняет лишний кадр, а паника в показе
    оставляет кадр без темпа
    → `a_present_that_did_not_wait_arms_the_refresh_deadline_only_for_a_wanted_frame`.
- **Проверка:** раздел Confirmation ADR-0462; прогоны выше становятся строками
  `platform-parity.toml`.
- **Состояние:** код ADR-0462 сделан на ветке `engine/swap-mode`; каждая ловушка держится
  названным тестом, и каждый тест падает со снятым исправлением (снятия в отчёте ветки):
  `a_fallen_mode_survives_resize_latency_change_release_and_rebuild`,
  `set_swap_mode_that_resolves_to_the_same_mode_still_updates_requested` и
  `a_configure_failure_under_immediate_falls_back_and_does_not_advance_the_fault_streak`,
  `a_surface_lost_under_immediate_keeps_immediate_after_recovery` и
  `a_window_attached_through_the_context_resolves_its_swap_mode_against_its_pacing`
  (`crates/flui-engine/src/gpu_context/swap_mode_tests.rs`),
  `app_swap_mode_reaches_the_desktop_slot_and_the_request_the_web_runner_keeps`
  (`crates/flui-app/src/app/runner/raster_host/tests.rs`),
  `a_desktop_windows_grant_reaches_the_application_through_its_handle` и
  `a_present_that_did_not_wait_arms_the_refresh_deadline_only_for_a_wanted_frame`
  (`crates/flui-app/src/app/runner/frame_driver/tests.rs`); таблица разрешения
  `a_swap_mode_resolves_against_the_pacing_and_the_offered_modes`. Период обновления не
  исключает `Mailbox` и `Immediate`: хост берёт период дисплея или 60 Гц, как запасной путь
  ADR-0353. Открыто: прогоны на устройствах (строки `swap-mode-tearing-on-windows`,
  `swap-mode-newest-on-x11`, `swap-mode-tearing-on-macos`, `swap-mode-adaptive-on-android`),
  смена режима окна после открытия (запись в `docs/gaps.md`), прогон темпа двух окон и перевод
  `desktop_placement` на растровый поток.

### T20. Гамма и контраст текста, маршрут цветных глифов

- **Что:** код ADR-0471: таблица Skia `CoverageTable` (8 строк яркости по 256 покрытий), текстура
  `R8Unorm` 256 на 8, функция `glyph_coverage` в одном файле WGSL для обоих конвейеров глифов;
  цветной глиф в покое рисуется на сетке своего размера до 256 px. После T43: передний план в
  ключе цветного глифа ставит `FontRegistry::color_glyph_foreground` на обоих маршрутах, штрих берётся фильтром
  площади.
- **До кода:** ловушки чтения ADR-0471; каждая держится названным тестом или комментарием:
  - `glyph_compact_z.wgsl` рисует маски тем же `in.color.a * coverage`: поправка в одном
    `glyph_instanced.wgsl` даёт два веса одной строки → `both_glyph_pipelines_apply_one_correction`;
  - яркость берётся из цвета экземпляра с отсечением в `0..1` (ADR-0470 пускает каналы вне) →
    `extended_text_colour_clamps_its_luminance`;
  - силуэт тени текста не поправляется: размытие и цвет приходят позже →
    `a_text_shadow_silhouette_is_not_corrected`;
  - маршрут поля просит ключ 48 px раньше, чем знает, что глиф цветной; цветной глиф в покое не
    должен оставлять пробную запись 48 px → `a_resting_colour_glyph_draws_at_its_device_size`;
  - глиф растеризуется после отсечения по ножницам, иначе невидимые эмодзи абзаца занимают
    страницу и вытесняют видимые → комментарий у растра цветного глифа в
    `record/batches/text.rs`;
  - глиф, который атлас не разместил, рисует образ поля 48 px и считается, а не пропадает →
    `an_unplaced_colour_glyph_draws_its_field_image`; глиф, чей образ поля тоже не размещён, не
    считается → `a_colour_glyph_neither_image_of_which_is_placed_is_not_counted`;
  - рамка отсечения до растра есть рамка самого растра: страйк по размеру, точка вариации,
    синтетический наклон → `a_color_image_lies_where_its_raster_lies`,
    `a_resting_colour_glyph_is_culled_by_the_box_its_image_lies_in`;
  - образ `COLR` шире 512 px растеризатор рисует контуром как маску в цвете текста; цветной глиф
    маской не рисуется → `an_oversized_colour_glyph_draws_the_largest_image_that_fits`;
  - тест масштаба ADR-0430 со строкой с эмодзи держится: в движении ключ не меняется →
    `a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place`;
  - золотые кадры текста перегенерируются один раз в PR кода §1, и тело PR называет каждый.
- **Проверка:** сделано. `coverage_table_matches_skia_at_sampled_points`,
  `coverage_table_is_identity_at_its_ends`, `extended_text_colour_clamps_its_luminance`,
  `coverage_between_entries_reads_between_them` (`resources/glyph_coverage.rs`);
  `text_ink_gap_between_light_and_dark_narrows`, `both_glyph_pipelines_apply_one_correction`,
  `a_text_shadow_silhouette_is_not_corrected`,
  `a_text_shadow_over_an_opaque_rectangle_is_the_instanced_shadow`
  (`painter/tests/glyph_coverage.rs`); `a_compact_glyph_is_axis_aligned_and_keeps_no_edge_bias`,
  `a_glyph_page_reads_back_from_its_lane` (`replay/flush/early_z.rs`);
  `a_resting_colour_glyph_draws_at_its_device_size`,
  `an_oversized_colour_glyph_draws_the_largest_image_that_fits`,
  `a_resting_colour_glyph_is_culled_by_the_box_its_image_lies_in`,
  `a_resting_colour_glyph_outside_the_scissor_is_not_rasterized`,
  `an_unplaced_count_outlives_the_atlas_a_font_source_replaces`
  (`painter/tests/colour_glyph_route.rs`); `an_unplaced_colour_glyph_draws_its_field_image`,
  `a_colour_glyph_neither_image_of_which_is_placed_is_not_counted`
  (`tests/colour_glyph_readback.rs`); `a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place`
  со строкой, которую кончает глиф `COLRv1`; `the_face_names_its_color_glyphs`,
  `a_color_image_lies_where_its_raster_lies` (flui-painting). Комментарий об отсечении до растра
  стоит в `resting_color_glyph` (`record/batches/text.rs`). Строка паритета `text-weight-against-the-platforms-text`
  (`crates/flui-native/platform-parity.toml`) держит сравнение с Core Text и другими хостами.
  Золотые кадры, взятые один раз из `readback-frames` прогона CI на lavapipe: `text_msdf`,
  `text_colrv1`, `paths_strokes_and_dashes` (`crates/flui-engine/tests/goldens/`) и
  `facade_card` (`tests/goldens/`). Прежние смешивали непоправленное покрытие в кодировке sRGB,
  а большой глиф `COLRv1` в `text_colrv1` был увеличенным образом 48 px.

### T21. LCD-сглаживание текста

- **Что:** ADR-0475 оставляет текст в оттенках серого и называет, что должно появиться, чтобы
  LCD вернулся (свойство поддерева, известное при записи; порядок субпикселей из настроек
  пользователя с поворотом выхода; переносимое смешивание по каналам; строки таблицы ADR-0471 по
  каналам). Кода задача не несёт, кроме теста `glyph_masks_are_one_channel`.
- **Проверка:** сделано. ADR-0475, реализован; `glyph_masks_are_one_channel`
  (`crates/flui-painting/tests/glyph_mask.rs`, подключён в `crates/flui-painting/tests/main.rs`)
  держит одноканальный формат `GlyphContent::Mask` (`data.len() == width * height`) и непустое
  покрытие видимых нецветных глифов при размерах с хинтингом 10, 14, 24, 48 и 64 px, крупных
  размерах контура выше 64 px, четырёх горизонтальных субпиксельных фазах, синтетических жирном и
  наклоне и осях вариативного веса и ширины; запись ADR-0475 удалена из `docs/gaps.md`.

### T22. SVG-глифы

- **Что:** код ADR-0476: порядок COLR, SVG, растровый шрифт, контур; `has_svg` у грани и правила
  «цветная грань» по трём флагам; документ ищется по записи, ограничен до и во время распаковки
  через `yazi` в ограниченный писатель `decompress_zlib_exact`, проверяется по числу `<` и `=`
  до того, как `roxmltree` под них резервирует, разбирается с `nodes_limit`; поддерево
  `id="glyphN"` с `use` глубиной до 8, обход ограничен числом посещённых узлов и глубиной;
  подмножество элементов и атрибутов §2; `SvgPaint` с `CurrentColor` и `Palette`; клип по
  контуру с пределом фигур, группа с прозрачностью и градиент без предумножения в
  `ColorGlyphCanvas`; сторона изображения уменьшается с числом проходов растра; кэши глифов (512
  и 8 МиБ) и документов (8 МиБ, ключ грань, смещение и длина); отказ под `panic::catch`,
  сохранённый до счёта и записи в журнал; счётчик `svg_glyphs_drawn_as_fallback` в отчёте кадра;
  передний план в ключе, если его читает COLR или SVG глифа; шрифт-образец с эталонами;
  `svgtypes` в `deny.toml`, если `cargo deny` попросит.
- **До кода:** ловушки чтения ADR-0476; каждая держится названным тестом или комментарием:
  - COLR, слишком большой при размере, уступает SVG того же глифа, и ключ тогда несёт цвет
    прогона → `a_colr_paint_too_large_gives_way_to_the_svg_glyph_in_the_runs_colour`;
  - холст молча отбрасывает слой и клип сверх пределов; для SVG это отказ `TooComplex` →
    `each_bound_draws_at_its_limit_and_refuses_past_it`;
  - ключ цветного глифа несёт передний план, а кэш операций нет: краска разрешается при растре →
    `current_color_follows_the_run`;
  - отказ одного глифа документа не трогает соседей → `one_glyphs_refusal_leaves_its_neighbours`.
- **Проверка:** сделано. `an_svg_glyph_matches_its_reference` (эталон градиента это растр
  `COLRv1` той же краски, клип и группа сверяются с точными цветами),
  `each_branch_of_the_subset_draws_what_svg_specifies` (20 рядов),
  `current_color_follows_the_run`,
  `a_colr_paint_too_large_gives_way_to_the_svg_glyph_in_the_runs_colour`,
  `a_palette_variable_takes_its_entry_or_fallback`,
  `each_bound_draws_at_its_limit_and_refuses_past_it` (15 пар),
  `svg_bounds_refuse_before_their_work` (14 рядов, не больше 12 МиБ за раз),
  `a_gzip_document_is_read_by_its_header` (13 рядов),
  `a_glyph_of_more_passes_has_a_smaller_image_side`, `the_glyph_cache_keeps_512_entries`,
  `the_glyph_cache_drops_the_least_recent_past_its_bytes`,
  `a_document_is_inflated_once_for_its_glyphs`,
  `records_at_one_offset_read_the_bytes_their_lengths_name`,
  `a_refusal_is_kept_before_its_event`, `one_glyphs_refusal_leaves_its_neighbours`,
  `a_refused_svg_glyph_is_read_once`, `a_vector_colour_glyph_keeps_its_subpixel_offset`,
  `an_svg_glyph_converts_within_its_budget` (`crates/flui-painting/tests/svg_glyph*.rs`);
  `a_conversion_that_panics_is_refused_as_malformed`; ряды SVG в
  `the_face_names_its_color_glyphs`,
  `only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it` и
  `a_color_image_lies_where_its_raster_lies`; `a_colour_face_in_a_text_list_moves_to_the_emoji_generic`
  с таблицей `SVG `; `an_svg_glyph_draws_in_colour_and_its_current_color_in_the_runs` и
  `a_refused_svg_glyph_draws_its_outline_and_is_reported_once`
  (`crates/flui-engine/src/tests/svg_glyph_readback.rs`); бенчмарк `svg_glyph_convert` (1,1 мс
  в release). Шрифты-образцы генерирует `flui_painting::testing::svg_glyph_font`,
  `svg_glyph_font_over_strike`, `svg_glyph_font_over_colr` и `svg_paths_font`, а не файлы
  репозитория. `svgtypes` 0.16 (Apache-2.0 OR MIT) не просит строки в `deny.toml`.

### T23. Записи против кода

- **Что:** один PR документов и комментариев, каждая правка сверена со строкой кода:
  - `error.rs:17-27, 288-294, 318`: `SurfaceLost` и `SurfaceValidation` описаны иначе, чем их
    разбирает `classify` (`executor/draw.rs:104-114`);
  - `ARCHITECTURE.md`, «Idle and memory release»: `Critical` опустошает не «every pool and
    cache», а пулы painter и blit;
  - `texture_cache.rs` и `ARCHITECTURE.md` называют кэш изображений LRU, он вытесняет самые
    большие;
  - ADR-0067 (поправка ADR-0305 §1) обещает неприкосновенность последнего кадра старейшего окна,
    код защищает только текущий кадр (`glyph_atlas.rs:478`), и при давлении на атлас окно B
    вытесняет глифы последнего кадра окна A, которое растеризует их снова каждый кадр; строится
    правило места в общем атласе (ADR-0480), а не правится запись (ниже, «Защита глифов»);
  - `docs/gaps.md`: долг внешних поверхностей записан дважды, а запись о NV12 молчит о P010;
  - `docs/gaps.md`: атлас масок отсечения ограничен на отправку; запись о сырых замках
    `parking_lot` не называет `flui-engine` (`device/domain.rs:6`);
  - комментарии об удалённой плитке SSAA и несуществующих модулях: `pipelines/variants.rs:10-11`,
    `record/batches/shapes.rs` (девять мест), `replay/flush.rs:471`, `pipelines/textures.rs:179`,
    `record/batches/gradients.rs:698`, `record/batches/paths.rs:1165`,
    `shaders/include/coverage.wgsl:5,13`, `fragment_second_source.wgsl:7,17`; непроверяемые
    «Performance Notes» в `rect_instanced.wgsl`;
  - комментарий `the_renderer_kernel_stays_inside_read_closure` называет порог sigma 4, в коде 12
    (`DUAL_KAWASE_MIN_SIGMA`).
- **Проверка:** `tools/prose-check.sh`; поиск каждого старого имени по `crates/` и `docs/` пуст.
- **Сделано:** записи сведены с кодом:
  - `SurfaceLost` и `SurfaceValidation` в `error.rs` описывают разбор `classify`: кадр не показан,
    слот получает следующее поколение (`SurfaceStale`);
  - `Critical` в «Idle and memory release» и в `FramePainter::reclaim` перечисляет то, что
    опустошается, и то, что остаётся (встроенные конвейеры, внешние текстуры, удерживаемая цель);
  - кэш изображений назван кэшем вытеснения по размеру (`resources.rs`, `texture_cache.rs`,
    «Frame-aged pools» в `ARCHITECTURE.md`), `LRU` остался за атласом глифов и малыми кэшами;
  - `docs/gaps.md`: долг импортов внешних поверхностей живёт в записи ADR-0444 §7, запись о
    DMA-BUF и DXGI называет P010, запись о пределах движка говорит о масках без атласа, запись о
    сырых замках называет `flui-engine`;
  - комментарии о плитке SSAA, о модуле `pipeline_cache`, файлах `profiler.rs` и
    `testing/inspect.rs`, порог сигмы 12 в комментарии теста размытия и «Performance Notes» в
    `rect_instanced.wgsl` исправлены или удалены; места, названные задачей в `shapes.rs`,
    `flush.rs`, `textures.rs`, `gradients.rs`, `paths.rs` и `variants.rs`, к этому времени
    исправила T1.
- **Защита глифов:** общий атлас окон освобождает место в порядке `DrawAtlas::addRect` Skia
  (ADR-0480): свободное место страницы, иначе рост страницы, на пределе устройства самые давно
  использованные глифы прежних кадров, иначе глиф теряется на кадр. До предела ничего не
  вытесняется, поэтому окна не отнимают друг у друга ни глифы, ни сохранённые записи
  (вытеснение глифа снимает записи, которые его называют, по поколению ADR-0461 §3). ADR-0480 заменяет правило ADR-0067 и пункт
  ADR-0305 §1 об атласе глифов и взвешивает отвергнутые: вытеснение до роста, вытеснение
  состарившихся до роста, порог по штампу старейшего показанного кадра, тот же порог с
  вытеснением на пределе, списки последнего кадра каждого слота и вторую страницу каждого вида
  (отложена). Проверка: `two_windows_whose_glyphs_overflow_a_page_together_grow_it_once_and_rasterize_each_glyph_once`,
  `the_recordings_each_window_keeps_survive_the_other_windows_misses_below_the_page_limit`,
  `at_the_page_limit_a_frame_evicts_older_glyphs_and_drops_only_what_its_own_glyphs_leave_no_room_for`,
  `a_window_frame_that_presents_twice_closes_an_atlas_frame_per_pass`,
  `at_the_page_limit_an_earlier_frames_pixels_keep_the_glyphs_a_later_frame_evicted` и
  `at_the_limit_a_glyph_no_freed_shelf_fits_is_dropped_and_the_evictions_stand`. Не сделано и
  записано в `docs/gaps.md`: сжатие страницы, вторая страница, смена источника шрифтов, общая для
  всех окон («A glyph page keeps the size it grew to»), и правило ADR-0305 §1 для кэша
  изображений, который вытесняет изображения другого окна каждый кадр («Accepted ADR sections not
  built yet»).

### T24. Ошибки GPU кадра в его исходе, одна классификация, один владелец долга

- **Что:** код ADR-0460:
  - `device::FrameErrors` домена, открытое `begin_frame_scope` на всех путях кадра: первая по
    времени ошибка потока кадра; вердикт до фиксации, кадр с ошибкой не фиксируется и не
    показывается и возвращает `Error::Gpu`; `reach()` для Metal; `inject` и `RefusedCalls` в
    `testing`; на wasm32 три области с ответом, которым владеет слот;
  - `executor::verdict::status_of` вместо `Recoverability` и `classify`; `FaultStreak` слота:
    сброс пейнтера и `Retry`, затем `Failed`, затем `DeviceLost`;
  - `flui_foundation::GpuFault` рядом с `SubmitVerdict` и `FrameFailureKind::GpuFault` в
    рантайме;
  - долг слота в `DamageTracker` с `Option<FullReason>`; `plan` только читает; кадр забирает
    долг ходом в `OwedDamage`, фиксация его поглощает, сбой и раскрутка возвращают как `Full`;
    `force_full_next_frame`, `presented()` и `reset()` уходят вместе с вызовами
    (`surface/slot.rs`, `headless.rs`, `frame/damage.rs`); T36 правит `protocol.rs` после T24;
  - `Drawn::Shown` хранит `PresentOutcome` бэкенда.

  Переписываются правило 5 и правило долга в ARCHITECTURE.md движка, документация `error.rs` и
  `executor/draw.rs`, упоминание `Recoverability` в ADR-0447.
- **До кода:** ловушки чтения ADR-0460; каждая держится названным тестом или комментарием:
  - Загрузка текстур идёт раньше кадра: `executor.rs:1205` зовёт `backend.apply_textures` до
    `render`, а окно открывают `begin_frame_scope` внутри путей кадра (`frame/protocol.rs:461`,
    `gpu_context.rs:474`, `painter.rs:215`); нехватка памяти при загрузке пишется в лог без окна,
    кадр потом падает на невалидной текстуре как `Validation` и получает `Failed` вместо `Retry` с
    освобождением → `an_upload_that_runs_out_of_memory_settles_as_out_of_memory` (окно открыто
    или загрузка ловится отдельно)
  - Чтение сбоя стоит между последней отправкой и `retained.commit` (`frame/protocol.rs:529-538`),
    а там же сбрасываются `force_full_next_frame` и `damage_off`: `OwedDamage` возвращает и
    третий флаг, иначе кадр с отключённым повреждением и сбоем оставит следующему кадру
    кэшированные куски → `a_faulted_damage_off_frame_gives_damage_off_back`
  - `ReclaimMode::Pressure(Critical)` освобождает `GpuResources`, а не удерживаемую цель и запас
    `FrameProtocol`: сброс на шаге 1 таблицы обязан дойти и до них, иначе невалидная текстура
    остаётся запасом и каждый второй кадр падает `Validation` →
    `a_faulted_frame_drops_its_retained_candidate_and_spare`
  - `status_of` держит статус каждого варианта таким, каким его даёт `classify` сегодня
    (`executor/draw.rs:105-118`), включая варианты, попавшие в `Retry` и `Failed` через
    `recoverability()`; таблица пишется из вывода старой функции до её удаления, расхождение
    `SurfaceValidation` (`Unrecoverable` против `SurfaceStale`) решено в её пользу осознанно →
    `status_of_answers_each_variants_status`; пользователи `recoverability` в
    `painter/tests.rs:2534,3011` и ссылки в доках `executor/backend.rs:39`, `error.rs:316` и
    `ARCHITECTURE.md` уходят вместе
  - `DeviceLost` из `GpuProgress` и `GpuUnavailable` не помечает домен потерянным, если ошибка
    вернулась мимо `DeviceDomain::poll` (`headless.rs:1267`): хост получает `DeviceLost`, а
    `note_loss` спрашивает `backend.is_device_lost()` и перестройки не запускает →
    `status_of_device_lost_variants_mark_the_domain_lost`
  - Рабочий поток кодирования не создаёт буферов и текстур (`frame/encode_worker.rs:40-46`,
    `scene3d/recording.rs:302`, `scene3d/ahead.rs:66-90`): нехватка памяти там сработает в
    обработчике на потоке рабочего, будет залогирована и дойдёт до отправки как `Validation`;
    тест на реальном wgpu идёт с рабочим потоком, а не со встроенным запасным путём (один
    процессор, переполненная очередь, wasm32), иначе проходит по числу ядер →
    `a_copy_encoded_on_another_thread_fails_the_frame_with_validation` и комментарий у
    `SideRecording`
  - `RefusedCalls::of` заменяет обработчик через `device.on_uncaptured_error`, а не цепляет:
    существующие тесты набора читают отказы через журнал окна, иначе тест с `RefusedCalls` снимает
    запись `FrameErrors` и кадр остаётся `Presented` →
    `refused_calls_read_the_window_log_and_keep_the_frame_errors_writer`
  - Позиция `CrossThreadMutex` окна ошибок пересекает поток как `handle` ADR-0323 §2; шлюза с
    перечнем позиций на `main` больше нет (правило держит читатель, AGENTS.md «Rules a reader
    holds») → комментарий у поля `FrameErrors::state` (`device/frame_errors.rs`) и правило 6
    `ARCHITECTURE.md` движка
  - сброс после `OutOfMemory` (строка 1 таблицы §2) идёт, пока пейнтер взят из контекста на
    время кадра (`gpu_context.rs:94`, `Option<Box<FramePainter>>`), а `GpuContext::reclaim`
    достаёт его через `if let Some(painter) = self.painter.as_mut()` (`gpu_context.rs:964-967`):
    вызванный до возврата пейнтера, он молча освобождает только цели слотов; на пути раскрутки с
    пойманной ошибкой пейнтер не возвращается вовсе, поэтому освобождение после отказа отдаёт то,
    что держит контекст (конвейеры блиттера, завершённая работа устройства), на каждом выходе
    кадра → `an_out_of_memory_frame_gives_back_the_blitters_pipelines_on_every_exit`
  - успешная перестройка сбрасывает счёт ADR-0267, и отказ в каждом кадре перестраивал бы
    устройство вечно → `FaultRebuilds` и `FAULT_REBUILDS` (`executor/verdict.rs`),
    `a_fault_every_frame_raises_fails_its_frames_after_two_rebuilds`
  - второй `DeviceDomain` на том же устройстве молча забирает обработчик ошибок у первого →
    `Error::GpuErrorHandlerReplaced`, `a_second_record_on_a_device_displaces_the_first`
  - пейнтер, атлас и конвейеры окна строятся до окна протокола кадра →
    `GpuContext::prepare_frame`,
    `a_painter_setup_the_device_refuses_fails_the_window_frame`
  - уже прочитанный отказ теряется, если очистка пейнтера паникует, а паника загрузки после
    отказа пропускает `after_fault` → `GpuContext::resume_refused`,
    `a_fault_read_before_a_panic_in_its_cleanup_is_kept`,
    `an_upload_that_panics_after_its_refusal_lets_the_textures_go`.
- **Проверка:** раздел Confirmation ADR-0460. Ошибки исполнения буфера команд на Metal (wgpu
  9545) становятся строкой `platform-parity.toml`.
- **Сделано (native):** ADR-0460 принят и переписан по коду (`FrameSubmissionScope::fault`,
  `arm` и `inject`, окно загрузок, долг платит показанный кадр); `Recoverability`,
  `Error::recoverability`, `classify`, `force_full_next_frame`, `presented()` и
  `DamageTracker::reset` удалены вместе с пользователями; правила 5 и 6, правило долга и окно
  ошибок в `ARCHITECTURE.md` движка, упоминание в ADR-0447 переписаны; строка
  `gpu-errors-reach-the-frame` в `platform-parity.toml`; протокол 0.51 с видом журнала
  `gpu_fault`. Тесты Confirmation: `a_mark_made_while_a_frame_runs_is_owed_to_the_next_frame`,
  `an_uncommitted_frame_gives_its_debt_back_in_full`,
  `a_faulted_damage_off_frame_gives_damage_off_back`,
  `a_gpu_fault_streak_retries_then_fails_then_loses_the_device` (исполнитель),
  `a_fault_streak_escalates_to_a_lost_device_while_rebuilds_remain` (`FaultStreak`),
  `a_fault_every_frame_raises_fails_its_frames_after_two_rebuilds`,
  `an_unshown_frame_neither_breaks_nor_extends_a_fault_run`,
  `a_lent_scene_the_device_refused_counts_in_the_slots_run`,
  `a_tick_that_cannot_draw_ends_the_ticks` (строка `GpuFault`),
  `a_panic_in_a_backend_call_after_the_draw_is_held_after_the_draws_own`,
  `a_panic_losing_the_device_after_a_refused_tick_is_held`,
  `status_of_device_lost_variants_mark_the_domain_lost`,
  `a_faulted_window_frame_is_neither_presented_nor_committed`,
  `a_faulted_frame_drops_its_retained_candidate_and_spare`,
  `an_out_of_memory_frame_gives_back_the_blitters_pipelines_on_every_exit`,
  `an_upload_the_device_refuses_fails_its_frame_on_each_path`,
  `an_upload_that_runs_out_of_memory_settles_as_out_of_memory`,
  `a_painter_setup_the_device_refuses_fails_the_window_frame`,
  `a_fault_read_before_a_panic_in_its_cleanup_is_kept`,
  `an_upload_that_panics_after_its_refusal_lets_the_textures_go`,
  `the_first_fault_of_a_frame_names_its_cause`,
  `the_handler_keeps_the_first_error_by_its_kind_and_counts_the_rest`,
  `a_second_record_on_a_device_displaces_the_first`,
  `metal_leaves_a_frames_errors_unobserved_and_browser_webgpu_is_observed`,
  `a_frame_that_panics_after_a_fault_settles_by_the_fault_and_holds_the_panic`,
  `a_frame_that_unwinds_after_a_fault_keeps_the_fault_for_its_owner`,
  `a_refused_call_fails_the_frame_only_on_the_frames_thread`,
  `a_copy_encoded_on_another_thread_fails_the_frame_with_validation`,
  `refused_calls_read_the_window_log_and_keep_the_frame_errors_writer`,
  `a_headless_capture_returns_the_frames_gpu_fault`,
  `warm_rect_gradient_text_record_allocates_nothing` (окно без выделений),
  `status_of_answers_each_variants_status`,
  `each_verdict_with_a_gpu_fault_reports_it_with_the_frames_count`,
  `a_settlement_carrying_a_gpu_fault_delivers_gpu_fault`,
  `a_refused_frame_without_a_fault_reports_no_gpu_fault`,
  `an_unshown_frame_is_recovered_as_its_reason_says` (строка `GpuFault`, `flui-testing`),
  `an_inline_frame_the_gpu_refused_reports_its_fault_to_the_runtime`,
  `a_threaded_frame_the_gpu_refused_reports_its_fault_to_the_runtime` (хост `flui-app`).
  Ожидание `every_render_outcome_settles_its_frame` изменено: кадр `DeviceLost` теперь помечает
  устройство потерянным, следующий ход его перестраивает и слот получает новое поколение.
- **Сделано (browser WebGPU §1):** три области ошибок (`device::error_scopes::ErrorScopes`,
  `ScopeAnswers`, `SlotFrameWaker`) на подготовке и проходе кадра, ограниченное кольцо ожидающих
  ответов по эпохам, пробуждение исполнителя, эскалация §2 и сброс удержанного состояния и
  долга повреждения (`LateFrameFault`, `UiRuntime::correct_settled_frame`,
  `RasterSlot::settle_late_faults`), запись в `docs/gaps.md` закрыта. Тесты Confirmation:
  `first_scope_fault_wins_and_wakes_once_per_epoch`,
  `clean_epochs_retire_without_unbounded_growth_or_wakes`,
  `stalled_promises_stay_bounded_and_closed_records_ignore_late_answers`,
  `error_scopes_pop_innermost_first_on_drop_and_capture_real_wgpu_errors`,
  `deferred_error_scopes_deliver_late_fault_and_reset_retained_damage`,
  `a_late_error_scope_fault_wakes_escalates_and_repaints_in_full`,
  `a_late_error_scope_answer_for_a_detached_slot_is_dropped`,
  `a_late_fault_for_an_undrained_settlement_corrects_it_in_place`,
  `a_late_gpu_fault_corrects_a_settled_frame_and_escalates_its_streak`,
  `an_inline_late_gpu_fault_wakes_and_corrects_the_settled_frame`. Прогон окна с отказом GPU на
  каждом хосте за строкой паритета.

### T25. Одна последовательность кадра

- **Что:** внеэкранный слот (`GpuContext::render_slot_at`) рисуется через `FrameProtocol::run`,
  как окно и захват, с `FrameCleanup` вместо ручного `finish_frame`; его кадр даёт исход T24.
- **Проверка:** существующие тесты внеэкранного слота; паника в нём оставляет те же счётчики и
  обслуживание кэшей, что у окна.
- **Цели:** одна последовательность на каждый путь кадра (кадр окна, такт, одолженная сцена,
  кадр внеэкранного слота, захват `HeadlessRenderer`), её шаги по порядку: отказ потерянному
  устройству и неприкреплённому слоту до работы, цель слота, отказ книги до записи текстур,
  загрузки и пейнтер под своим окном ошибок (`prepare_frame`), `FrameProtocol::run` слота с
  `FrameCleanup`, вердикт окна ошибок, отчёт `SlotReport::of`, выход контекста (пейнтер назад или
  отпущен, сброс записей текстур, отказ для исполнителя). Каждый выход каждого вида рисования
  (кадр окна и внеэкранного слота, одолженная сцена, захват) оставляет контекст в одном
  состоянии; одолженная сцена только не даёт отчёта.
- **Ловушки:**
  - внеэкранный кадр после одолженной окну сцены рисовал шрифтами сцены плагина: путь не выбирал
    источник шрифтов → `OffscreenSlot::render` (`select_font_source`),
    `an_offscreen_frame_after_a_lent_scene_draws_with_the_ordinary_fonts`
  - кадр, раскрученный паникой, отпускает пейнтер, и его записи уходят вместе с ним; шаг
    `unwound` его очистки выселяет их раньше, и следующий отчёт их считает → `FrameSteps::unwound`
    обоих видов слота, поле `next_evictions` строк паники в
    `every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path`
  - загрузки внеэкранного слота шли под окном кадра, а не своим → `GpuContext::prepare_frame`,
    `an_upload_the_device_refuses_fails_its_frame_on_each_path`
  - внедрённая ошибка кадра доходила только до внеэкранного пути, а кадр без отправки тратил её →
    контекст одалживает взведённые `SubmitFaults` пейнтеру на кадр и забирает невстреченные
    (`GpuContext::draw_slot`), `an_armed_submission_fault_waits_for_a_frame_that_submits`
  - захват читает удержанные записи, сэмплирует треки в покое и не измеряется на GPU → ветка
    `SlotDraw::Capture` в `GpuContext::draw_slot`,
    `a_capture_replays_kept_recordings_samples_tracks_at_rest_and_is_untimed`
  - внеэкранный слот теперь носит долг повреждения между кадрами: неудачный кадр с
    `Full(DamageOff)` оставляет выключатель до кадра, который зафиксирован →
    `OffscreenSlot::render` (`apply_damage`, `owed.paid()`),
    `an_offscreen_slot_owes_a_failed_frames_damage_off_until_a_frame_commits`
  - кадр, который дошёл до `finish_frame` и вернул ошибку, закрывал память дважды: второй кадр
    атласа глифов и второй проход памяти → `FramePainter::close_draw_memory` в
    `GpuContext::draw_slot`, поле `atlas_frames_closed` строки ошибки отправки в
    `every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path`
  - паника между выдачей пейнтера и его кадром (`begin_draw`) должна отпустить пейнтер через
    `keep_pipelines`, чья книга не держит его держателей, на обоих видах слота → содержимая
    настройка в `GpuContext::draw_slot`, строка паники настройки и поле `holders_charged` в
    `every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path`.
- **Сделано:** `GpuContext::render_slot_at` и `draw_window` заменены одним `GpuContext::draw_slot`
  (виды `SlotDraw::Frame`, `Capture`, `Lent`); внеэкранный слот (`gpu_context/offscreen.rs`)
  держит свой `FrameProtocol` и рисует план `FramePlan::Direct` шагами `OffscreenFrame`;
  `prepare_window_frame` стал `prepare_frame` для обоих видов слота; `WindowReport` и
  `WindowFrame` стали `SlotReport` и `SlotFrame`; `InjectedFault` заменён
  `painter::SubmitFaults`, которые контекст одалживает пейнтеру на кадр; `render_window` удалён,
  тесты рисуют через `RasterBackend::render`. Книга памяти (T13) идёт по той же
  последовательности: `begin_draw` в содержимой настройке и одно закрытие памяти
  (`close_draw_memory`) на каждый вид рисования, `OffscreenFrame` отдаёт книгу пейнтера
  (`FrameSteps::ledger`). Записи `ARCHITECTURE.md` движка, ADR-0063,
  ADR-0068, ADR-0459 и ADR-0460 переписаны. Тесты:
  `every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path` (успех, ошибка отправки, отказ
  GPU, паника отправки, паника отправки и очистки, отказ и паника очистки, паника после загрузок,
  паника настройки до кадра, потерянное устройство, снятый слот, с тем, держит ли книга памяти
  держателей пейнтера; для кадра окна, кадра внеэкранного слота, одолженной сцены
  и захвата), `a_slot_with_nothing_to_draw_into_answers_before_any_work`,
  `an_offscreen_frame_after_a_lent_scene_draws_with_the_ordinary_fonts`,
  `an_armed_submission_fault_waits_for_a_frame_that_submits`,
  `a_capture_replays_kept_recordings_samples_tracks_at_rest_and_is_untimed`,
  `an_offscreen_slot_owes_a_failed_frames_damage_off_until_a_frame_commits`; строка окна с
  паникой кадра в `a_fault_read_before_a_panic_in_its_cleanup_is_kept`. Кадр, который устройство
  отвергло, отпускает пейнтер без шага `unwound`, и его записи следующий отчёт не считает:
  строки отказа в той же таблице держат `next_evictions: Some(0)`.

### T26. Одна таблица режимов смешивания

- **Что:** одна нумерация `BlendMode` для WGSL и одна функция на режим в `blend_math.wgsl`;
  `color_filter.wgsl` и `advanced_blend.wgsl` вызывают её; номер режима в шейдере выводится из
  того же перечисления, что `blend_state_for`.
- **Проверка:** `blend_oracle.rs`, `coverage_blend_readback.rs`, `gradient_blend_readback.rs`
  без правки ожиданий; тест, что номер каждого режима в WGSL совпадает с Rust.
- **Сделано:** номер режима в шейдере это индекс объявления варианта `BlendMode`
  (`shaders::blend_mode_number`, `src/shaders/blend_mode.rs`); `blend_math.wgsl` объявляет
  константу `BLEND_*` на режим и пишет каждую формулу один раз: `blend_composite` (любой режим),
  `blend_porter_duff` с множителями `blend_porter_duff_factors`, `blend_porter_duff_covered`
  (составление с покрытием без деления), `blend_advanced` с `blend_separable` и
  `blend_non_separable`. `advanced_blend.wgsl`, `color_filter.wgsl` и `portable_coverage.wgsl`
  (теперь модуль WESL) вызывают их; `mode_to_u32`, `blend_mode_to_u32` и `mode_index` удалены.
  Тест `shaders::blend_mode::tests::every_blend_mode_has_one_number_in_wgsl_and_rust` читает
  константы из встроенного текста `blend_math.wgsl` и названных конвейеров (`ADVANCED_BLEND`,
  `MODE`, `TEXTURE_FILTERED`, `TEXTURE_FILTERED_ISOLATION`, `PORTABLE_COVERAGE`), требует хотя бы
  одну в каждом, падает на объявлении, которое не разобрал, и падает, если поменять местами два
  номера; `a_blend_mode_number_is_its_declaration_index` держит порядок.
  `tests::mode_filter_readback::a_mode_filter_matches_the_cpu_blend_for_every_mode` сверяет слой
  и изображение с фильтром каждого из 29 режимов с `Color::blend` на полупрозрачных цветах;
  `a_modulate_filter_clamps_an_extended_range_destination` держит зажим: фильтр `ColorFilter::Mode`
  зажимает в `[0, 1]` и Modulate, как остальные режимы, а прежде его произведение над
  назначением выше 1.0 (цель с плавающей точкой) оставалось выше 1.0.
  `replay::portable_coverage::tests::an_advanced_mode_is_refused_by_the_coverage_composite` держит
  отказ составления с покрытием для расширенного режима. Ожидания трёх наборов не правились;
  `cargo heli nextest run -p flui-engine --features testing` проходит, кроме
  `tracks::the_raster_thread_draws_a_spring_while_the_owner_is_blocked`, который на этом
  Windows-хосте падает и без правки.

### T27. Геометрия контура: пунктир, ключ кэша, пределы, атлас

- **Что** (внутри ADR-0098 §6, ADR-0454 §5 и ADR-0306 §4):
  - пунктир: допуск сплющивания по ширине штриха (допуск заливки, делённый на `1 + w/2r`) или
    штрих каждого отрезка кривой без сплющивания; узор в ключе кэша; все штрихи одним вызовом
    lyon как один путь из подпутей; сверх `MAX_DASH_SEGMENTS`, `MAX_DASH_INTERVAL_TRANSITIONS` и
    при неверном узоре счётчик кадра и трасса вместо молчаливой сплошной линии
    (`record/tessellator.rs:991-993,1047-1050,1124-1131,1160-1163`); комментарий у
    `tessellator.rs:88` исправлен;
  - корзина масштаба в ключе кэша относительная (`log2` масштаба с шагом 1/16), а не
    `round(s*100)` (`path_cache.rs:634-640`);
  - координаты за пределом `f32` отказываются при записи (проверка ADR-0306 §4; тесселятор уже
    не выдаёт неконечных вершин, `Tessellator::finite_geometry`, но молча), предел числа
    команд пути до lyon (`tessellator.rs:1227`, `paths.rs:1363`, `batches.rs:432-436`);
  - режим смешивания атласа сочетает цвет спрайта с изображением, а режим краски составляет
    результат (`layers/dispatcher/commands.rs:257`, `record/batches/images.rs:921`);
  - устаревшие комментарии `painter/draw.rs:342-348`, `paths.rs:1165`, `gradients.rs:698`,
    `state_stack.rs:421`.
- **Проверка:** readback кривой под пунктиром против той же кривой сплошной в пределах штриха;
  пунктир сверх предела считается в счётчиках; один путь при масштабах 0,005 и 0,0149 даёт два
  ключа; путь с
  координатой 1e39 отказан с `RecordError::Geometry`; атлас с `Src` и `Modulate` против формулы.
- **Сделано:**
  - пунктир режет `record/tessellator/dash.rs` (`DashCut`): штрих кривой это сама кривая,
    разрезанная `split_range` на концах штриха и обведённая с допуском штриха; длину кривой
    обход меряет по её сплющиванию с допуском заливки; все штрихи одним вызовом lyon; узор
    начинается заново на каждом контуре, как в Skia и HTML canvas; нулевой штрих это точка под
    круглым и квадратным концом (квадрат повёрнут по пути) и ничто под срезанным. Неверный узор,
    больше 4096 штрихов или 16384 интервалов рисуют сплошную линию, считаются в
    `RasterCounters::dashed_strokes_drawn_solid` и пишут трассу `debug`. `DashPattern::is_valid`
    принимает правило SVG: интервалы конечны и не отрицательны, сумма конечна и больше нуля.
    Тесты: `record::tessellator::tests::a_dash_of_a_curve_lies_on_the_curve`,
    `a_dash_pattern_with_zero_negative_or_non_finite_entries`, `a_square_dot_is_turned_to_the_path`,
    `each_contour_starts_the_dash_pattern_again`, `every_dash_of_a_stroke_is_stroked_in_one_call`,
    `dashed_stroke_caps_emitted_segments_and_falls_back_to_solid_stroke`;
    `tests::dashed_stroke_readback::a_dashed_curve_lies_within_its_solid_stroke` (поворот и
    неравномерный масштаб) и `a_dashed_stroke_drawn_solid_is_reported`;
  - ключ кэша путей держит узор штриха (отпечаток в `GeometryParams`, сам узор сравнивается
    побитно), ширину, которой lyon обводит (у волосяной линии это пиксель при точном масштабе), и
    корзину масштаба `round(log2(s) * 16)`; пунктир кэшируется на обоих маршрутах (сплошном и
    шейдерном). Тесты: `record::path_cache::tests::a_scale_bucket_is_relative_to_the_scale`,
    `a_stroke_key_holds_its_dash_pattern_and_its_hairline_width`,
    `record::batches::paths::tests::a_dashed_stroke_is_cached_under_its_pattern`;
  - `record::batches::paths::tessellate_outline` до lyon отказывает путь с координатой за `f32`
    (`GeometryError::Unrepresentable`, «path coordinate past f32») и путь с числом команд больше
    остатка бюджета элементов кадра (`RecordError::Limit`, «tessellated path commands») на всех
    маршрутах (заливка, штрих, пунктир, шейдер, размытие маски). Тесты:
    `a_path_coordinate_past_f32_is_refused_with_a_geometry_error` (поворот и неравномерный
    масштаб), `a_path_past_the_element_budget_is_refused_before_lyon`;
  - режим атласа сочетает цвет спрайта (назначение) с изображением (источник), как
    `VertexBlendMode` (ADR-0457 §2), режим краски составляет результат: все 29 режимов идут по
    одному квадовому маршруту (`LoadedImage::append`, включая мозаичные большие изображения), без
    цветов и при `Src` рисуя изображение, при `Modulate` оттеняя цветом спрайта, а в остальных
    режимах сочетая интерполированный сэмпл с цветом спрайта через
    `ImageSourceFilter::sprite_blend` (`postFilterSampledImage`), после чего цвет краски оттеняет
    результат единообразно во всех режимах. Эмиттер частиц передаёт `Modulate`. Тесты:
    `tests::atlas_blend_readback::an_atlas_blend_mode_combines_each_colour_with_its_sprite` (`Src`,
    `Modulate`, `Dst`, `SrcAtop`, `Multiply` против формулы под поворотом и неравномерным
    масштабом, плюс компенсирующийся сдвиг `1e8 - 1e8` и атомарный сброс неверного спрайта),
    `the_paint_blend_mode_composites_the_atlas`;
  - комментарии `painter/draw.rs`, `gradients.rs` и `state_stack.rs` уже исправлены в T1;
    комментарии `paths.rs` о некэшируемом пунктире и `tessellator.rs` о грубом допуске пунктира
    переписаны вместе с кодом.
  - Каждый тест падает без своей правки (правка снята вручную, тест прогнан, файл восстановлен):
    корзина `round(s * 100)` роняет `a_scale_bucket_is_relative_to_the_scale`; ключ без узора
    роняет `a_stroke_key_holds_its_dash_pattern_and_its_hairline_width` и
    `a_dashed_stroke_is_cached_under_its_pattern`; ширина `paint.stroke_width` в ключе роняет
    первый из них на волосяной линии; без проверки `f32` и без `admits_elements` падают оба теста
    отказа; без сброса узора у контура падает `each_contour_starts_the_dash_pattern_again`; вызов
    lyon на каждый штрих роняет `every_dash_of_a_stroke_is_stroked_in_one_call` и счёт вызовов в
    тестах `paths.rs`; прежний `is_valid` роняет
    `a_dash_pattern_with_zero_negative_or_non_finite_entries` и
    `a_square_dot_is_turned_to_the_path`; точка без ребра нулевой длины и квадратная точка без
    длины роняют их же; разрез по ломаной с допуском 0.5 роняет
    `a_dash_of_a_curve_lies_on_the_curve` и readback кривой (128 при пределе 64 на пиксель,
    сумма 3445 против 957 у правки); без счётчика и без его забора в `painter_reports` падают
    тесты счётчика; прежняя маршрутизация атласа роняет оба теста атласа.

### T28. Частичный кадр по цене повреждения

- **Что:** код ADR-0464: у слота одна удержанная цель; кадр рисует в неё на месте внутри своей
  одной отправки, частичный кадр через прямоугольный проход ADR-0454 §3, который T28 строит сам
  (T1 его не строит: прямоугольники повреждения рисуются по всей цели под ножницами); `valid`
  снимается перед
  отправкой и ставится по вердикту кадра (ADR-0460); кандидат, запасная, засев `begin_encoded` и засев целой
  поверхности частичного кадра в `painter.rs` уходят; `GpuWork::copied_bytes` и `resolved_bytes`.
- **До кода:** ловушки чтения ADR-0464; каждая держится названным тестом или комментарием:
  - `GpuWork` считает числа копий, а не байты: `FrameEncoder::copy_texture_to_texture` только
    наращивает `texture_copies` (`frame/encoder.rs:219`), не читая размер копии, а поле лежит в
    `flui-foundation` (`raster_counters.rs:14-31`) и сворачивается через `AddAssign` в рантайме и
    `testing`; `copied_bytes` берётся из размера, который кадр кодирует, `resolved_bytes` там, где
    кодируется проход с `resolve_target`, показ в окно не входит; ожидания
    `texture_copies(1)` и `texture_copies(3)` (`tests/version_readback.rs:1595,1616`) и
    `gpu_context/tests.rs:194` сдвигаются от копий по прямоугольникам, и PR говорит, почему
    прежнее число было неверно
    → `a_frame_counts_the_bytes_it_copies_and_resolves_apart_from_the_presentation_blit`;
  - корневой проход частичного кадра с `LoadOp::Load` строят два хоста, и каждый переносит
    целевое изображение целиком: `SwapchainFrame::content` (`surface/present.rs:350-376`) и
    `CaptureFrame::content` (`headless.rs:1029-1056`); снять нужно общий путь `effective_load`
    (`painter.rs:684-726`, `replay/flush.rs:1004`), а не копию в одном хосте, иначе байты каретки
    на поверхности остаются прежними при зелёном тесте на захвате
    → `a_caret_frame_copies_its_rect_on_the_swapchain_host_and_on_the_capture_host`;
  - вся атомарность держится на одной отправке: `queue.submit` в пути кадра один
    (`frame/protocol.rs:529`), и любой второй вызов в нём (фильтр, трёхмерная сцена, внешняя
    текстура) оставляет полузаписанное изображение на экране после сбоя между отправками; тест
    считает отправки кадра с каждой из этих веток, а не только с простой сценой
    → `a_retained_frame_makes_one_submission_whatever_its_content` и комментарий у
    `frame/protocol.rs:run` с правилом единственной отправки.
- **Проверка:** раздел Confirmation ADR-0464; perf-сценарий мигающей каретки при 3840×2160:
  байты копий и разрешения на кадр по прямоугольнику каретки; `region_frames_match_a_full_frame`
  без правки ожиданий.

### T29. Предел ядра фильтров

- **Что:**
  - гауссов проход ограничен числом отсчётов на ось; сигма сверх предела идёт через уменьшение
    при любом режиме плитки и любой анизотропии (сейчас Kawase только при 12 < σ ≤ ≈71,7,
    отношении осей ≤ 1,5 и Decal или Clamp, `effects.rs:871-892`, а иначе O(σ) отсчётов в полном
    разрешении, `blur.wgsl:101`, до отказа всего кадра по бюджету, `resources.rs:222-235`);
  - усечённый гауссиан и Kawase рисуют одну сигму (сейчас усечение на √3σ даёт около 0,81σ, и
    анимация сигмы прыгает на 12);
  - один предел радиуса морфологии в `flui-painting` читают `apply_morphology`, `support_radius`
    и замыкание повреждения (сейчас шейдер режет на 512, `morphology.wgsl:133`, а план и повреждение нет);
  - размытие фона с режимом не Decal даёт замыканию повреждения `Unbounded`
    (`transform_renderer_growth`, `flui-layer/src/damage/closure.rs`), и каждый кадр с любым
    повреждением перерисовывает всю поверхность: дальность такого размытия ограничена областью
    чтения;
  - периодическое размытие (Repeat, Mirror) читает период из своего входа, а не край буфера
    (`image_filter.rs:169-171,216-219`).
- **Проверка:** размытие sigma 100 на 10 укладывается в предел отсчётов; сигма по обе стороны
  каждой смены маршрута рисует одну ширину; морфология радиуса 600 рисует то, что план;
  Repeat по контенту шире области просмотра совпадает со снимком; размытие фона Clamp при
  повреждении вне его дальности даёт частичный кадр.
- **Сделано:** гауссов проход читает не больше `MAX_BLUR_RADIUS` (36) отсчётов на сторону
  (`record::effects::kernel_radius`, один радиус прохода для драйвера и CPU-оракула), сигма
  сверх него идёт маршрутом с уменьшением входа по оси (`blur_downsample_levels`,
  `blur_reduced_sigma`, `filters/blur.rs`) при любом режиме плитки и анизотропии
  (`a_blur_of_sigma_100_on_10_fits_the_sample_bound`, `a_blur_of_sigma_100_on_10_draws_both_sigmas`
  по обеим осям, `a_halved_blur_tiles_at_its_content` для Repeat, Mirror и Clamp,
  `a_halved_blur_writes_inside_its_damage_footprint`, уменьшенный выход размытия фона сверен с
  CPU в `layer_effects_capture_as_specified`); проход взвешивает отсчёты сигмой ядра
  (`blur_kernel_sigma`), Kawase берёт смещение из одной измеренной модели дисперсии
  (`kawase_tap_offset`) и самую мелкую глубину от 3 до 5, которая рисует сигму
  (`desired_kawase_levels`, до ≈66,4; дальше маршрут с уменьшением), и все маршруты рисуют данную
  сигму (`a_gaussian_pass_draws_the_sigma_it_is_given`,
  `a_near_isotropic_sigma_past_12_takes_the_shallowest_pyramid_that_draws_it`,
  `an_animated_sigma_draws_one_width_across_each_route_change`: ширина на сигму по обе стороны
  смены маршрута меняется меньше чем на один 8-битный уровень края, 1/(255 φ(1)) ≈ 1,6 %: проход
  без расширения сигмы ядра расходится с пирамидой на 1,7 %, смена глубины на lavapipe на 1,3 %);
  `MAX_MORPHOLOGY_RADIUS` читают `apply_morphology`,
  `support_radius` и замыкание (`a_morphology_of_radius_600_draws_what_the_plan_says`,
  `a_morphology_past_its_limit_reaches_the_limit`); замыкание размытия фона в любом режиме
  плитки ограничено его чтением, а периодическое размытие слоя заполняет весь спрос
  (`a_backdrop_blur_reads_its_kernels_reach_in_every_tile_mode`,
  `a_layers_tiled_blur_fills_its_demand`,
  `a_clamp_backdrop_blur_with_damage_outside_its_reach_gives_a_partial_frame`); периодическое
  размытие на любом проходе цепочки держит в кадре фильтра ту часть периода входа, которую читают
  завёрнутые отсчёты, пока кадр не шире двух спросов по оси, а дальше режет период краем кадра
  (`a_periodic_blur_tiles_the_whole_period_of_its_input`: x и y, Repeat и Mirror, после цветовой
  матрицы, сверка с CPU-оракулом, потому что золотые кадры пишутся только на lavapipe CI;
  `a_repeat_blur_over_a_long_strip_still_draws`; `a_wrapped_tap_reads_the_end_its_tile_mode_names`,
  `the_frame_holds_a_period_only_within_twice_its_demand`).

### T30. Ленивое декодирование KTX2

- **Что:** код ADR-0474: `Image::content()` с `ImageContent::{Pixels, Ktx2}`, `Image::data()`
  удаляется; `Ktx2Image::decode_level_rgba8` возвращает `Ktx2DecodeError::{NoDecoder, Blocks}`;
  кэш текстур декодирует уровни только для загрузки на устройство без формата и хранит отказ
  записью под ключом изображения (`ktx2_images_refused`); вызывающие `data()` переходят на
  `content()`: кэш текстур, загрузка внешних текстур, отпечаток списка,
  `EnvironmentMap::try_from_equirect`, учёт байтов кэша изображений, `Serialize`, отпечаток
  пикселей шва отрисовки. После T10: `ImagePixels` в `ImageContent::Pixels`; до него формат
  RGBA8. `GlyphImage::data()` у атласа глифов и кадра Wayland это другой тип, он остаётся.
- **До кода:** ловушки чтения ADR-0474; каждая держится названным тестом или комментарием:
  - имя `paint::ImageDecodeError` занято ошибкой загрузки; ошибка блоков называется
    `Ktx2DecodeError` → `a_ktx2_without_a_cpu_decoder_is_refused_no_decoder`;
  - учёт кэша изображений не должен вызывать декод →
    `the_image_cache_charges_a_ktx2_entry_its_blocks`;
  - отказ не повторяется каждый кадр: запись отказа живёт в кэше текстур →
    `a_broken_ktx2_image_is_refused_once`;
  - кэш текстур общий для всех слотов контекста, поэтому конец кадра слота не снимает отказ;
    отказов не больше `MAX_REFUSALS`, вытесняется давнее всех нарисованный →
    `a_refusal_stands_across_the_frames_of_every_slot_and_is_reported_once`,
    `the_refusals_keep_the_most_recently_drawn_up_to_their_cap`;
  - декодер включает признак `flui-painting`, а не `flui-engine`: тесты движка спрашивают
    `Ktx2Format::supports_cpu_decode` → `a_broken_ktx2_image_is_refused_once`;
  - ключ текстуры `with_options` не строит цепочку для KTX2, и запись это не меняет → комментарий
    у ветки KTX2 в `TextureKey::with_options`.
- **Проверка:** тесты раздела подтверждения ADR-0474; `ktx2_readback.rs`.
- **Сделано:** все ловушки держатся названными тестами и комментарием у ветки KTX2 в
  `TextureKey::with_options`. Формат пикселей остался у `Image::pixels` из T10, а не полем
  `ImageContent::Pixels`: у одного факта один источник, и `Rgba8` отвечает за KTX2. `texture2ddecoder` 0.1.2 не отказывает испорченным блокам, поэтому
  `a_broken_ktx2_image_is_refused_once` берёт отказ `NoDecoder` (`ASTC` на устройстве без него, сборка
  без `ktx2-software-decode`); добавлены `Ktx2DecodeError::NoLevel`,
  `ExternalTextureError::Ktx2Frame`, `EnvironmentMapError::Undecodable`, счётчики
  `RasterCounters::ktx2_levels_decoded` и `ktx2_images_refused` в телеметрии кадра и devtools.
  Тесты: `a_ktx2_image_holds_no_pixels`, `a_ktx2_fingerprint_follows_its_blocks`,
  `a_ktx2_image_round_trips_through_serde`, `an_encoded_ktx2_level_starts_on_a_16_byte_boundary`,
  `block_formats_decode_on_the_cpu_as_the_feature_says` (`flui-painting`);
  `a_ktx2_image_on_a_device_with_its_format_is_never_decoded`,
  `a_fallback_upload_decodes_each_level_once`, `a_decoding_upload_holds_one_decoded_level_at_a_time`,
  `a_ktx2_without_a_cpu_decoder_is_refused_no_decoder`, `a_broken_ktx2_image_is_refused_once`,
  `a_refusal_stands_across_the_frames_of_every_slot_and_is_reported_once`,
  `the_refusals_keep_the_most_recently_drawn_up_to_their_cap`,
  `a_critical_reclaim_drops_the_refusals_and_a_moderate_one_keeps_them`,
  `a_ktx2_frame_is_refused_as_an_external_texture` (`flui-engine`);
  `the_peak_of_a_window_is_what_it_held_at_once_above_its_start` (`flui-foundation`);
  `a_ktx2_image_command_names_its_image_by_size_format_and_blocks` (`flui-rendering`);
  `the_image_cache_charges_a_ktx2_entry_its_blocks` (`flui-assets`);
  `a_ktx2_equirect_projects_its_decoded_first_level` (`flui-painting`, `scene3d`).

### T31. Границы модулей движка

- **Что:** ряды ADR-0458 §1. Сначала тест `top_level_modules_import_downward` со списком
  исключений по (откуда, куда, имя), равным сегодняшним пересечениям; затем переезды M1–M16
  из §3, каждый отдельным изменением, каждый удаляет свои исключения; ARCHITECTURE.md получает
  карту модулей по рядам. Деление полей `FramePainter` между записью и воспроизведением решает
  направление 9; деление `RasterExecutor::service` по шагам решает направление 10.
- **До кода:** ловушки чтения ADR-0458; каждая держится названным тестом или комментарием:
  - M12 переносит порядок `GpuResources::reclaim` (`resources.rs:603-631`): граф и 3D отдают
    текстуры в пул слоя, затем пул урезается; уровни зависят от режима (`Pressure(level)` урезает
    кэш текстур, `Transient` его не трогает, LUT и 3D на `Moderate`, буферы и пул на `Critical`);
    `ReplayResources::reclaim` повторяет их по режимам, а не одним уровнем →
    `a_reclaim_empties_the_layer_pool_of_the_textures_a_frame_left_held`
    (`gpu_context/tests.rs:4375`) и
    `transient_reclaim_keeps_the_texture_cache_and_trims_luts_moderately`
  - `GpuReplay::submit` отпускает граф на обоих выходах (`replay.rs:450` ошибка подготовки 3D,
    `replay.rs:473` обычный); после переезда графа в `ReplayResources` оба выхода сохраняют вызов,
    иначе кадр с ранней ошибкой держит транзиенты до следующего кадра →
    `a_frame_that_fails_before_replay_releases_the_graph_transients`
  - Тест порядка читает формы, которые автор не написал бы первыми: `syn::visit` не заходит в
    токены макроса (`crate :: B` ищется по `TokenStream`), `crate::GpuContext` без модуля идёт
    через `pub use` корня, `crate::device::GpuInit` это ребро к `gpu_context`, `super::super::`,
    `cfg(all(test, feature = "testing"))` против `cfg(any(test, ..))`, `impl` чужого типа; файлы
    находятся обходом `mod` от `lib.rs`, а не перечнем `src/` →
    `import_walk_reads_every_form_of_a_path` (фикстуры-исходники рядом с
    `top_level_modules_import_downward`)
  - Список исключений по (откуда, куда, имя): ветка, начатая до переезда, добавит использование
    переехавшего имени и позеленеет на своей базе, а `main` покраснеет после слияния; сообщение
    теста называет переезд записи, чтобы автор ветки знал, куда перенести использование →
    комментарий у списка исключений в `crates/flui-engine/tests/` рядом с
    `top_level_modules_import_downward`
  - Список исключений строится прогоном обхода на `HEAD` первого изменения, а не копируется из
    таблицы ADR (155 рёбер, 44 пары, 131 имя считались на `70ca2dced6`): первый тест падает на
    расхождении со списком, и это расхождение чинится списком, а не подгонкой чисел →
    комментарий у `top_level_modules_import_downward`
  - M12 переписывает строку ADR-0429 §3 о владельце `FrameGraph` и убирает запись M12 из
    `docs/gaps.md` в том же изменении; поиск `rg` по «`GpuResources` владеет графом» в
    `ARCHITECTURE.md` и ADR → комментарий у записи M12 в `docs/gaps.md`
- **Проверка:** `top_level_modules_import_downward` без исключений; тесты движка без правки
  ожиданий; `warm_*_allocates_nothing`.

### T32. Отчёт о понижении устройства

- **Что:** выбранное устройство сообщает хосту `DeviceReport`: бэкенд, имя адаптера, его вид
  (`Discrete`, `Integrated`, `Virtual`, `Software`; программным считается и WARP, и адаптер
  Vulkan или GL с `DeviceType::Cpu`, например lavapipe и llvmpipe) и набор лимитов, которые
  `required_limits` урезал по адаптеру (`or_worse_values_from`, `device/adapter.rs:279`).
  `BackendFailure::reason` из строки становится типом `BackendRefusal` (`NoAdapter`,
  `SurfaceUnsupported`, `DeviceRefused`) с исходным текстом wgpu рядом. Запись не нужна:
  порядок бэкендов не меняется, это отчёт и тип ошибки внутри одного крейта и его фасада.
- **Проверка:** тест выбора устройства с урезанными лимитами адаптера сообщает урезанные поля;
  тест на lavapipe сообщает `Software`; таблица отказов по каждому варианту `BackendRefusal`.
- **Сделано:** `device::DeviceReport` (бэкенд, имя адаптера, `AdapterKind` с `Unknown` для
  `DeviceType::Other`, который отдают WebGPU браузера и многие драйверы GL, и `LimitReduction`
  на каждое поле). Бэкенд берётся у ответившего адаптера: попытка аппаратного Direct3D 12, на
  которую ответил WARP, отчитывается `Dx12Warp`. `GpuContext::device_report` читает адаптер
  контекста, так что после пересборки отчёт называет новый адаптер, и отдаёт `None`, пока
  устройство потеряно; `None` и у устройства без попытки бэкенда (вне экрана, пробник no-op
  набора `testing`). Исполнитель читает `RasterBackend::device_report` при каждом сдвиге
  здоровья устройства и после установки нового в запись, которую читает `DeviceReportReader`
  с любого потока; хост кладёт его при размещении исполнителя и снимает при выводе,
  `AppHandle::device_report` отдаёт приложению (`DeviceReport`, `AdapterKind`, `LimitReduction`
  выходят через `flui-app` и фасад). Лимиты устройства и отчёт считает одна функция
  `adapter::negotiated_limits`; `required_limits` удалена. Пробник пишет в `gpu_probe` отчёт
  `GpuDevice::report` отданного устройства; `gpu_device_installed` пишется после завершения
  установки. `BackendFailure::reason` стал `BackendRefusal`, текст wgpu в `detail`; шаг отказа
  ставит место ошибки в `probe::answer`.
  Тесты: `device::report::tests::the_report_names_each_limit_the_adapter_lowered` (точный набор
  полей и размер текстуры 2D), `the_report_names_the_backend_and_limits_of_the_adapter_that_answered`,
  `a_report_reads_as_its_backend_adapter_kind_and_every_lowered_limit`,
  `the_adapter_kind_follows_the_driver_and_the_software_attempt`,
  `device::probe::tests::the_probed_device_reports_the_adapter_and_limits_it_was_granted`
  (`GpuContext::probe` над `testing::NoDisplay`; в шаге GPU CI с `FLUI_REQUIRE_GPU` на lavapipe
  падает, а не пропускается), `warp_reports_a_software_adapter` (только Windows),
  `gpu_context::tests::the_device_report_is_withdrawn_while_the_device_is_lost` (до потери,
  потеря, усыновление с паникующим подписчиком), `engine_it`
  `executor::the_device_report_follows_the_device_the_executor_draws_on`, `flui-app`
  `runner_close::the_handle_reports_the_device_the_windows_draw_on`,
  `each_backend_refusal_reaches_the_host_with_wgpus_words`,
  `a_backend_is_refused_at_the_step_that_failed`. `DeviceRefused` из `probe::answer` тест не
  вызывает: адаптер не отказывает в лимитах и возможностях, урезанных по нему самому.

### T33. Устойчивость золотых кадров

- **Что:** опыт ADR-0400 §6: 30 снимков по 100 прогонов на образе CI и на двух поколениях
  процессоров; по его итогу допуск золотых кадров движка либо остаётся 0, либо получает число.
  Запись «The engine's goldens hold on one adapter» в `docs/gaps.md` теряет пункт об опыте.
- **Проверка:** отчёт прогона в PR; допуск в `goldens.toml` равен измеренному.

### T34. Обход слоёв: кусок с ошибкой вне кадра, одна стопка состояния

- **Что:** код ADR-0463: `ChunkScope` на каждый записываемый кусок с откатом к `ChunkEntry`
  (`SegmentMark::rewind`, порядок рисования, глубина компоновщика, сохранения, клип, заряды
  бюджета, слоты глифов); ошибки слоя (`Geometry` кроме `PathCommandLimit`, `ImageFilter`,
  `Backdrop`, `External`) в слоте куска; проверка входа эффекта с `Step::SkipSubtree`; долг
  границ для незарегистрированной внешней текстуры у реестра; `RasterCounters::chunks_left_out`
  и первый `LeftOut`; одна стопка областей диспетчера с ёмкостью в художнике, очищаемая в начале
  кадра. Остальные находки аудита `layers/`, без нового решения:
  - полный кадр отсекает узлы вне видимой области, как частичный (`walk.rs:181,258,271`);
  - одно преобразование `ImageFilter` вместо двух (`dispatcher.rs:312-381`,
    `dispatcher/state_stack.rs:300-422`), повторы в `image_filter.rs` и `walk_chunks_in_bounds`;
  - сегмент и текстура пула возвращаются на каждом выходе `offscreen.rs` через охранник
    (`offscreen.rs:103-129,337-386`, `image_filter.rs:133-198`).

  Слой непрозрачности с нулевой альфой обходится по-прежнему: сумму переносов читает
  разрешитель последователей. Переезд `compositor.rs`, `offscreen.rs` и `image_filter.rs`
  остаётся за T31 (ADR-0458, M9 и M11).
- **До кода:** ловушки чтения ADR-0463; каждая держится названным тестом или комментарием:
  - ошибка слоя попадает в проход двумя путями: через защёлку (`RecordingBudget::record_error`,
    `record/budget.rs:53`, затем копия в `record_error` сегмента и в каждый наследник сегмента) и
    возвратом `crate::Error` прямо из `Recorder` (`layers/walk.rs:339-401`, маска шейдера и
    подложка); защёлка первой ошибки отказывает каждому следующему `charge` и `charge_elements`
    (`budget.rs:67-93`), поэтому ошибка слоя не должна лечь в неё даже на миг, иначе все
    следующие куски оставлены; перехват стоит на месте возникновения
    → `a_chunk_left_out_does_not_latch_the_budget_so_the_next_sibling_charges`;
  - деление на ошибки куска и ошибки кадра идёт одним полным `match` без `_` над `crate::Error`
    и `RecordError`: `Geometry` делится на `PathCommandLimit` (кадра) и остальное (куска),
    `PreparedResourceLimit`, `UnsupportedMaskShader` и неотображённые подложкой варианты не
    попадают в четыре вида `LayerFault` молча
    → `every_error_variant_is_classified_as_chunk_or_frame_by_one_total_match`;
  - отказ входа эффекта называет один из четырёх видов `LayerFault`, а неконечное преобразование
    и неизвестный вариант `ColorFilter` ни в один из них не ложатся сами: сейчас неизвестный
    вариант открывает сбалансированный пустой слой ради совместимости вперёд
    (`layers/dispatcher/state_stack.rs:212-280`), и это поведение меняется на пропуск слоя с
    предупреждением
    → `an_unknown_color_filter_variant_leaves_its_layer_out_with_a_named_kind`;
  - через публичный `Canvas` несбалансированного списка в отладочной сборке не получить
    (`Canvas::finish` держит `debug_assert!` на пустой стек), поэтому закрытие и полы проверяются
    на художнике, а «pop без push» предупреждает и ничего не меняет в любой сборке
    → `an_unbalanced_list_is_closed_by_its_scope`,
    `a_list_with_extra_restores_keeps_the_walks_save_and_layer` и
    `a_pop_without_a_push_leaves_the_save_depth_unchanged`.
- **Проверка:** раздел Confirmation ADR-0463; тест полного кадра, где узел вне окна не входит в
  обход; счётный тест тёплого кадра без аллокаций диспетчера.
- **Сделано:** `ChunkScope` (`painter/chunk_scope.rs`) на каждый список, картинку дерева и вход
  эффекта; слот ошибок у `RecordingBudget` (`FaultSlot`); деление ошибок
  (`record/fault.rs`); `DrawSegment::rewind`, `GpuStateStack::mark`/`rewind`/`hold_floor`,
  `LayerFloor` и `LayerCompositor::abandon_top`; `RasterCounters::chunks_left_out`,
  `first_left_out`, `LeftOut`, `LayerFault` во `flui-foundation`; одно предупреждение на кадр
  (`walk::report_left_out`); стопка `WalkScope` в художнике вместо `clip_frames`,
  `transform_scopes` и `followers`; полный кадр отсекается поверхностью. Ловушки:
  - защёлка → `a_chunk_left_out_does_not_latch_the_budget_so_the_next_sibling_charges`
    (`painter/tests/chunk_scope.rs`); второй путь, возврат из `Recorder`, классифицирует
    `Recorder::refuse` в `layers/walk.rs`, а `record_backdrop_filter` пишет ошибку подложки в
    слот через `record_error`;
  - деление → `every_error_variant_is_classified_as_chunk_or_frame_by_one_total_match`
    (`record/fault.rs`);
  - неизвестный `ColorFilter` → `an_unknown_color_filter_variant_leaves_its_layer_out_with_a_named_kind`,
    который зовёт `LayerDispatcher::refuse_color_filter`, единственное тело ветви `_` в
    `push_color_filter`;
  - дисбаланс → `an_unbalanced_list_is_closed_by_its_scope`,
    `a_list_with_extra_restores_keeps_the_walks_save_and_layer` и
    `a_pop_without_a_push_leaves_the_save_depth_unchanged` (`painter/tests/chunk_scope.rs`);
  - очистка кадра после раскрутки → `a_frame_begun_after_an_unwound_scope_starts_with_none_open`;
  - откат после печати слоя и вина внутри слоя списка →
    `content_before_a_list_survives_the_rewind_of_a_seal_its_layer_made`,
    `a_fault_inside_a_lists_layer_reaches_the_list_through_its_restore`;
  - заряды соседнего сегмента → `a_rewind_gives_back_what_a_kept_sibling_segment_charged`;
  - границы в пикселях кадра (проективная группа, меш-поверхность, проективное преобразование) →
    `left_out_bounds_are_in_the_frames_pixels_where_a_list_stands_in_others`;
  - один счёт на список за кадр из нескольких проходов →
    `a_list_two_damage_rects_reach_is_left_out_once` (`tests/layer_walk_readback.rs`);
  - `break` после вины и предупреждение пути `record_frame_content` →
    `a_list_records_nothing_after_its_fault`, `a_frame_that_left_a_list_out_warns_once`.
- **Тесты:** `a_list_that_faults_is_left_out_and_its_sibling_draws_at_its_position`,
  `a_picture_layer_that_faults_is_left_out`, `an_effect_whose_input_is_refused_is_not_entered`,
  `a_full_frame_does_not_enter_a_node_outside_the_window` (`tests/layer_walk_readback.rs`);
  `a_fault_after_a_save_layer_takes_the_layer_back`,
  `a_fault_after_a_seal_takes_the_marked_segment_back`,
  `an_entered_effect_keeps_its_layer_and_closes_its_slot`,
  `an_unbalanced_list_is_closed_by_its_scope` (`painter/tests/chunk_scope.rs`);
  `a_panic_inside_a_faulting_lists_scope_fails_only_its_frame`,
  `a_panic_at_the_frames_left_out_warning_fails_only_its_frame`,
  `two_panics_in_a_walk_keep_the_first` (`gpu_context/layer_walk_tests.rs`);
  `a_warm_walk_of_nested_clips_and_transforms_allocates_nothing`
  (`tests/warm_frame_allocations.rs`); тёплые кадры `dashboard_grid_early_z_scaling_allocs_and_gpu_work`
  и `warm_retained_boundary_repaint_and_scene3d_record_allocate_nothing` держат ноль аллокаций
  под отсечением полного кадра, для чего путь `SubtreeCull` держит восемь узлов на стеке.
  Ожидания `layer_effects_capture_as_specified`, `a_frame_counts_the_chunks_it_records`,
  `scroll_one_row_under_fixed_clip`, `twin_renderers_tear_down_without_blocking`,
  `registry_frames_upload_replace_resize_and_retire`,
  `save_layer_output_preserves_damage_and_recovers_after_invalid_clip`,
  `clip_layers_read_back_as_the_clip_contract_specifies`,
  `surface_selection_and_layer_compositing_read_back_as_specified`,
  `foreground_filter_invalid_parameters_refuse_and_recover` и
  `rsuperellipse_sdf_matches_cpu_path_and_handles_anisotropic_normals_and_tiny_radii` переведены
  с ошибки кадра на исход «вне кадра» (кадр показан, список не нарисован) и на отсечение полного
  кадра; ожидания `Limit`, маски без понижения и ошибки закрытия маски оставлены.
- **Не сделано (в `docs/gaps.md`):** охранник `offscreen.rs` (ждёт переезда модулей по ADR-0458).
  Достроены сверх первой партии: долг границ внешней текстуры у `ExternalTextureRegistry` (§3,
  `registering_a_missing_external_texture_redraws_its_owed_bounds`), освобождение слотов глифов
  на откате `ChunkScope` (`GlyphAtlas::release_scope`,
  `a_rewound_chunk_releases_its_glyph_slot_pins`), единое преобразование `ImageFilter` через
  `filter_chain::lower`, тест ошибки внутри `MeshSurfaceLayer`
  (`a_fault_inside_a_mesh_surface_is_left_out_and_its_sibling_draws`), поля `first_left_out_*` в
  событии `frame telemetry` и `flui-devtools`, и `SubtreeCullScratch` + `WalkScratch` без
  аллокаций глубже восьми границ (`a_warm_walk_deeper_than_eight_boundaries_allocates_nothing`).

### T35. Запись и воспроизведение: мёртвое состояние и привязки тёплого кадра

- **Что:**
  - `reclip` и `same_clip` в `record/cache/splice.rs:16-21,156,233` вычисляются и не
    используются: уходят;
  - стопы всех градиентных сегментов кадра идут в одну текстуру рампы, строка на сегмент, рост
    удвоением, держатель переходного класса ADR-0461, вместо текстуры и группы привязок на
    сегмент с пулом в 16 (`replay/ordered.rs:99-100,159-162`); отвергнуто: пул по числу сегментов
    прошлого кадра (чередование 20 и 3 сегментов создаёт текстуры через кадр, всплеск без
    границы);
  - группы привязок таблиц клипов и клипов тесселяции читают пул форм через динамическое
    смещение: одна группа на буфер пула, новая только при росте буфера (`ordered.rs:567-578`,
    `early_z.rs:697-710`, `flush.rs:382-390`); группа по ключу содержимого отвергнута, так как
    пул перематывается каждый кадр; `HashMap` в `flush.rs:335-336` остаётся std, ключи от
    содержимого приложения;
  - `RasterCounters` считает созданные за кадр текстуры и группы привязок;
  - `DrawSegment::attachment_to_root` всегда единичная у каждого писателя
    (`command_ir.rs:507,517,552`), но ADR-0102 §3 и ADR-0428 описывают её как часть решения:
    поле остаётся до записи, которая их заменит (направление 12).
- **Проверка:** счётный тест тёплого кадра с 20 сегментами градиентов и клипов и с чередованием
  20 и 3 сегментов: счётчики созданных текстур и групп привязок равны 0.
- **Ловушка из T13:** живые счётчики wgpu гасят создание с последующим освобождением, так что
  счёт созданий растёт там, где объект делается (`create_texture` и `create_bind_group`
  движка), а не читается из wgpu; тот же счёт держит строку Confirmation ADR-0461 о тёплом кадре
  → `warm_frame_creates_no_textures_or_bind_groups`.

### T36. Граф проходов: мёртвое планирование, корзины размеров

- **Что:**
  - порядок проходов в графе это порядок объявления (`graph/compile.rs:230-242`); складывание
    очисток и `side_effect` не имеют производственного прохода (`compile.rs:244-286`) и уходят
    вместе с `let _ = desc` (`compile.rs:422`); ветка `writer == pass_idx` (`compile.rs:161-164`)
    недостижима и уходит;
  - чтение временной текстуры, которую никто не пишет, становится `CompileError`, а не привязкой
    пуловой текстуры со старыми текселями (`graph/transient.rs:43-54`);
  - `sort_by_key` временных интервалов (`compile.rs:425`) становится `sort_unstable_by_key`, без
    кучи при любом их числе;
  - заголовок `graph/frame.rs:1` («один `RenderGraph` кадра») говорит, что вне графа: вложения
    MSAA, маски клипа, цели 3D.
- **Проверка:** тест компиляции графа с непрочитанной записью и с чтением без писателя; счётный
  тест кадра с 200 временными текстурами без аллокаций.
- **Не входит:** корзины размеров текстур меняют ключ ADR-0454 §3 и смысл размера, который читают
  UV слоя и проходы фильтров, а живость 3D-графов держит выбор `memoryless` ADR-0414 §5: оба
  решаются записью направления 19 (текстуры).

### T37. Оффскрины слоёв по содержимому и свёртка непрозрачности

- **Что** (внутри ADR-0102 §6, заменившего ADR-0099 §1–§4: область слоя и режим не меняются,
  меняется только размер текстуры):
  - одна функция размера оффскрина. Для слоя, чей режим сохраняет назначение под прозрачным
    источником (`BlendMode::keeps_destination_under_transparent_source`), и для попиксельных фильтров,
    переводящих прозрачный пиксель в прозрачный (`Matrix` без сдвига альфы, `ColorAdjust`, `ColorLut`
    и цветовой фильтр с тем же свойством, проверенным по коэффициентам), это границы содержимого
    (объединение границ кусков эффекта, `EffectScope` сцены) ∩ область ADR-0102 §6 ∩
    повреждение; для остальных режимов и фильтров это область целиком, как сейчас. Фильтр, читающий за
    пиксель (`Blur`, `Dilate`, `Erode`, `Transform`, `Compose`), берёт вход из
    прообраза своего выхода по своей карте, а не из вьюпорта (`painter/layer.rs:135-164`,
    `painter/image_filter.rs:80-86`);
  - свёртка непрозрачности (`painter/opacity_elision.rs:31-44`): альфа 0 в режиме, сохраняющем
    назначение, отбрасывается первой проверкой; принимается клип композиции, выровненный по осям
    и содержащий каждую отрисовку, так что ножницы повреждения и клип прокрутки её не запрещают;
  - один порог единичной непрозрачности: `opacity_is_identity` (`layer_scope.rs:188-190`, точное
    `>= 1.0`) остаётся, сравнение с `f32::EPSILON` в `layers/compositor.rs:415` уходит.
- **Проверка:** счётный тест: иконка 24 px, гаснущая в окне 3840×2160, берёт оффскрин размера
  иконки; слой `Src` того же размера берёт свою область целиком; размытие над малым виджетом
  в частичном кадре берёт вход по прообразу своего выхода; непрозрачность над 3
  непересекающимися прямоугольниками под клипом прокрутки не берёт оффскрина; слой с альфой 0 под
  клипом ничего не записывает; альфа `1.0 - f32::EPSILON / 2` берёт слой; readback каждого
  случая против того же кадра без свёртки.
- **Сделано:**
  - единая функция `offscreen_layer_bounds` (`painter/bounds.rs`) сжимает вложение слоя до
    `layer_content_bounds ∩ region` при `BlendMode::keeps_destination_under_transparent_source` и
    попиксельных фильтрах без засветки прозрачного чёрного (`Matrix` с конечными весами и
    `m[19] <= 0.0`, `ColorAdjustment`, `ColorLut`, `Gamma`, `ColorFilter::Mode` с нулевым множителем
    источника на прозрачном фоне, включая `Modulate`), сохраняя полную область ADR-0102 §6 для
    разрушающих режимов и фильтров, меняющих прозрачный чёрный; `sdf_box_bounds` и `circle_bounds`
    учитывают полное расширение вершинного квада SDF под сдвигом и `subpixelShape` под поворотом,
    а `layer_geometric_bounds` даёт точные геометрические границы без бахромы сглаживания для
    `u.content_rect_uv` у `TileMode::Clamp`, `Repeat` и `Mirror`;
  - `save_layer_with_filter` и `save_layer_clipped` (`painter/layer.rs`) проходят через
    `composite_region` и `composite_clip`; `filter_desired_output` и `queue_image_filter`
    (`painter/image_filter.rs`) пересекают видимый выход со всеми охватывающими областями и клипами
    слоёв перед обратным проходом `required_input`, удерживая область источника в кадре эпохи для
    `Clamp`, `Repeat` и `Mirror` даже при непересекающемся внешнем клипе;
  - `try_elide_opacity_segment` (`painter/opacity_elision.rs`) первой проверкой отбрасывает
    `opacity <= 0.0` в режимах, сохраняющих назначение, сворачивает до 64 непересекающихся
    `SrcOver`-рисунков `Rect`/`Circle`/`Glyph` внутри `ClipChain::axis_aligned_interior`
    (`record/clip_chain.rs`, обходящего всю цепочку до корня) с пересечением ножниц родителя, а
    `layers::compositor::composites` убирает допуск `f32::EPSILON` в пользу единого порога `>= 1.0`.
- **Проверка сделанного:**
  `fading_24px_icon_in_4k_window_sizes_offscreen_to_content_while_src_keeps_region` (`2 304 B`
  `ICON_4K_TRANSIENT_BYTES` против `33 177 600 B` `FULL_4K_TRANSIENT_BYTES`),
  `blur_and_composed_filters_in_partial_frame_size_input_from_output_preimage`,
  `disjoint_rects_under_scroll_clip_and_damage_scissor_allocate_zero_offscreens` (`0` оффскринов),
  `zero_alpha_under_clip_records_nothing_and_sub_epsilon_below_one_takes_a_layer`
  (`SUB_EPSILON_BELOW_ONE`),
  `content_sized_offscreens_and_clipped_opacity_elision_match_reference_readback`,
  `scaled_tiled_blurs_keep_unpadded_geometric_domain_without_transparent_gutter`,
  `tiled_blurs_inside_clipped_opacity_retain_disjoint_source_domain`,
  `rotated_subpixel_and_sheared_rects_under_clip_keep_group_isolation_and_full_fringe`,
  `empty_inner_rect_under_difference_or_non_rect_ancestor_returns_none`.

### T38. Сетки путей на GPU

- **Что:** код ADR-0466: `ResidentMesh` в `CachedPath` (`gpu: Option<ResidentMesh>`), учтённый в
  книге памяти; `ResidentMeshDraw` (ключ, поколение, аффинная матрица) в записи сегмента;
  экземплярный вариант конвейера фигур с позициями в слоте 0 и экземплярами в слоте 1; проверка
  поколения при сращивании записи; `RESIDENT_MESH_VERTICES` по замеру.
- **До кода:** ловушки чтения ADR-0466; каждая держится названным тестом или комментарием:
  - порядок рисования: запечённая геометрия идёт одним пакетом сегмента
    (`add_tessellated_with_key`, `record/batches.rs:395-407`), экземпляр идёт в список
    экземпляров, и запечённый A, резидентный P, запечённый B под `SrcOver` рисуются как A, B, P;
    сегмент закрывается вокруг экземпляра (`target.seal()`, как после не-`SrcOver`) или порядок
    хранится явно; экземпляр строится на каждом `PipelineKey` пути, а режимы, читающие цель,
    остаются запечёнными
    → `resident_mesh_keeps_draw_order_between_baked_neighbours`;
  - слияние подряд идущих рисунков одной записи («один вызов отрисовки») берёт ключом ещё
    ножницы, `active_clip` и `PipelineKey` (`batches.rs:395-399`): иначе второй рисунок пройдёт
    через ножницы и клип первого
    → `consecutive_resident_draws_under_different_scissors_stay_separate_draws`;
  - цвет и ширина идут из `effective_stroke_paint` каждого рисунка
    (`record/batches/paths.rs:1073-1076`:
    тонкий штрих расширен до пикселя, альфа умножена на ширину в устройстве), а не из исходной
    краски, и ключ кэша строится от расширенной краски
    → `a_resident_hairline_stroke_matches_the_baked_one_under_scale`;
  - резидентным становится только попадание на `paths.rs:1108`: маска-фильтр, градиент
    (`draw_shaded_path`) и пунктир выходят раньше, потому что экземпляр несёт один цвет
    → `a_gradient_filled_path_stays_baked_whatever_its_size`;
  - запись только помечает запись «нужна», буферы создаёт prepare воспроизведения
    (`replay/flush.rs:150-175`) после записи кадра; экземпляр, чьих буферов к воспроизведению нет
    (отказ потолка ADR-0461, вытеснение между фрагментами, смена устройства), не рисует молча
    ничего и не падает: рисуется запечённым из позиций записи (`CachedPath::vertices` остаются,
    пока меш резидентен, и учтены), а `generation` меняется и при `ReplaceInPlace`
    (`record/path_cache.rs`, `InsertAction`) и при смене эпохи ресурсов
    → `a_resident_draw_whose_buffers_are_gone_at_flush_draws_baked`;
  - «два такта подряд» считается по тактам ADR-0461, а не по `last_used_frame`
    (`path_cache.rs:149`), только по попаданиям записи (сращённый кусок `get` не зовёт) и
    обрывается пропущенным тактом; порог точен: 255 вершин запечено, 256 резидентно
    → `a_mesh_hit_on_non_consecutive_ticks_stays_baked` и `resident_threshold_is_exact`;
  - `GpuWork::uploaded_bytes` (`flui-foundation/raster_counters.rs:15-37`) считает каждую запись
    в буфер за кадр, в том числе вершины сегментов через пул (`replay/flush.rs:394-406`) и
    экземпляры; сорок байт в Confirmation это шесть и четыре `f32` экземпляра (ключ и поколение не
    пишутся), поэтому тест берёт кадр, где кроме пути ничего не пишется, или вычитает фон; рост
    `draws` в базовой линии `path_heavy_frame` (ADR-0454) намерен, и `## Preflight` называет
    причину
    → `uploaded_bytes_of_a_resident_path_frame_is_the_instance_only`;
  - экземплярный вариант строится при четырёх выборках, как остальные семейства содержимого
    (`PipelineKey` несёт число выборок, ADR-0454 §1), с теми же состояниями смешения и глубины,
    что у запечённого пути
    → `resident_and_baked_path_read_back_equal_under_rotation_and_non_uniform_scale` (строка
    Confirmation).
- **Проверка:** раздел Confirmation ADR-0466; замер `path_scene` при 100, 256, 1 000 и 10 000
  вершин в design.md и базовой линии perf.
- **Сделано:** `ResidentMesh` в `CachedPath` (`record/path_cache.rs`, порог
  `RESIDENT_MESH_VERTICES = 256`, два такта `DrawTick` подряд, заряд обеих половин в `MemoryLedger`
  и `DroppedBytes` при вытеснении/замене/сбросе); 40-байтный `ResidentMeshDraw` и
  `ResidentMeshBatch` (`record/command_ir.rs`, `DrawRun::ResidentMesh`); экземплярный вариант
  конвейера фигур (`shaders/shape_instanced.wgsl`, `PipelineSet::resident_shape_cache`, прогрев в
  `DeferredPipeline::{FourSample, Shape, ShapeIsolation}`); проверка поколения при сращивании
  (`PathCache::retain`, `painter/chunk_scope.rs`) и запечённый откат в `replay/flush.rs` при
  отсутствии GPU-буферов; `GpuWork::uploaded_bytes` в `flui-foundation`, `flui-engine`,
  `flui-runtime`, `flui-testing` и `flui-devtools`; строка паритета для WebGL2 и GLES в
  `crates/flui-native/platform-parity.toml`.
  Тесты: `uploaded_bytes_of_a_resident_path_frame_is_the_instance_only`,
  `resident_and_baked_path_read_back_equal_under_rotation_and_non_uniform_scale`,
  `an_evicted_resident_mesh_in_a_cached_recording_misses_at_splice`,
  `a_mesh_retessellated_every_frame_by_a_crossing_scale_stays_baked`,
  `resident_mesh_keeps_draw_order_between_baked_neighbours`,
  `consecutive_resident_draws_under_different_scissors_stay_separate_draws`,
  `a_resident_hairline_stroke_matches_the_baked_one_under_scale`,
  `a_gradient_filled_path_stays_baked_whatever_its_size`,
  `a_resident_draw_whose_buffers_are_gone_at_flush_draws_baked`
  (`tests/resident_path_readback.rs`), `a_mesh_hit_on_non_consecutive_ticks_stays_baked`,
  `resident_threshold_is_exact`, `replace_in_place_mints_new_generation_and_retires_gpu_bytes`
  (`record/path_cache.rs`), `resident_path_mesh` (`tests/perf.rs`, `perf/baseline/resident_path_mesh.toml`).

### T39. Краска: одно правило градиента, отказы вместо пропусков

- **Что:**
  - одна функция проверки градиента для отрисовки и маски шейдером (`gradients.rs:258-326` и
    `shader_mask.rs:16-98` расходятся: маска не проверяет схлопывание развёртки и точность
    радиального);
  - градиент с неверным порядком остановок или с несовпадением длин `colors` и `stops`
    отказывается при записи как одна команда, по правилу ADR-0306 §4 (`finite.rs`), и
    считается, а не роняет весь кадр (`gradients.rs:319-323`) и не расставляет остановки молча
    (`batches.rs:473-477`); поля градиента открыты и десериализуются, поэтому конструктор этого
    не удержит;
  - изображение шейдера, не загрузившееся, даёт отказ рисования со счётчиком
    `RasterCounters::shader_images_missing` ADR-0467 §1, а не `Ok(())` (`replay.rs:551`);
  - таблица остановок запечатывает сегмент на пределе строк устройства, а не роняет кадр при
    воспроизведении (`gradients.rs:341-348`, `replay/flush/ordered.rs:350-358`);
  - одна нумерация `BlendMode` в шейдерах (T26) и типизированный путь вместо выпуска в SrcOver
    при расширенном режиме в `blend_state_for` (`variants.rs:200-216`);
  - документация `Shader` говорит интерполяцию `Srgb` без предумножения и развёртку при
    start > end.
- **Проверка:** маска с развёрткой, которую отрисовка отклоняет, отклоняется маской тем же
  `UnsupportedMaskShader`; градиент с перепутанными остановками отказывается одной командой, а
  кадр рисуется; 257 градиентов по 4096 остановок на пределе WebGL2 рисуются; незагруженное
  изображение считается в `shader_images_missing`.
- **Не здесь:** общий проход для подряд идущих рисований расширенного режима и для подряд идущих
  `ShaderFill` меняет границы сегментов и требует своего ADR; цена записана в отчёте
  направления 17.
- **Сделано:**
  - правило остановок одно: `Shader::check_stops` (`flui-painting`, ошибка
    `GradientStopsError`): хотя бы один цвет, остановки по одной на цвет и не убывают. Холст
    отказывает рисованию с таким градиентом одной командой и считает его в
    `RefusedOps::gradients` (`PaintVerdict`, `DrawOp::every_paint`; ADR-0306 §4 переписан);
    градиент без цветов тоже отказ, а не заливка цветом краски;
  - в движке `gradient_rule` (остановки через `check_stops`, их конечность, круги
    радиального, углы развёртки) и `validate_gradient_payload` (правило и упаковка по границам)
    одни для заливки формы и пути, размытия маски и маски шейдером (`supported_mask_shader`
    проверяет `gradient_rule`, `end_shader_mask` вызывает `validate_gradient_payload` по
    `source_bounds`); `Shader::InColorSpace` хранит плоский `ColorSpaceGradient` без вложенности;
    `shader_to_gradient_stops` зажимает конечные позиции в `[0, 1]` и больше не расставляет
    отсутствующие;
  - альфа краски масштабирует цвета градиента, как у изображения и программы
    (`shader_to_gradient_stops(_, opacity)`); сплошной шейдер по-прежнему несёт весь свой цвет
    (`painter_solid_shaders_use_effective_colors_for_compositing`); `BoxDecoration` и
    `Skeleton` рисуют градиент непрозрачной краской;
  - сегмент запечатывается до градиента, чьи остановки не вошли бы в 2048 строк таблицы
    (`GRADIENT_STOP_TABLE_ROWS`, `GRADIENT_STOPS_PER_SEGMENT`);
  - `blend_state_for` отвечает `Option`: расширенный режим даёт `None`, и каждый вызов называет
    маршрут, который его отвёл, вместо молчаливого `SrcOver`;
  - документация `Shader`, `GradientColorSpace::Srgb` и `Paint::color`: интерполяция `Srgb` без
    предумножения, развёртка при `end_angle` меньше `start_angle`, альфа краски под шейдером.
- **Проверка сделанного:** `gradient_refusal_contract` (`check_stops_states_the_gradient_rule`,
  `a_draw_whose_gradient_breaks_the_rule_is_refused_and_counted`,
  `a_non_finite_stop_counts_under_geometry`,
  `a_save_layer_whose_gradient_breaks_the_rule_still_opens`,
  `a_decorations_gradient_paints_over_an_opaque_paint`);
  `a_mask_refuses_the_gradients_a_fill_refuses` и строки маски в
  `competing_effect_errors_and_limits_recover`; `a_gradient_paint_draws_at_its_paint_alpha`
  (три вида градиента, три пространства, прямоугольник, путь и размытие маски под
  поворотом); `a_segment_seals_before_its_stop_table_outgrows_every_device` и
  `the_stop_table_rows_are_every_devices_floor`;
  `colorless_gradient_is_refused_not_filled_solid`.
- **Осталось:**
  - `RasterCounters::shader_images_missing` и отказ рисования незагруженного изображения
    шейдера решает ADR-0467 §1, который предложен, а не принят; `replay.rs` возвращает
    `Ok(())` без счёта до его принятия;
  - 257 градиентов по 4096 остановок в одном кадре упираются в бюджет записи кадра
    (1 000 000 элементов, `RecordingBudget::default_frame`) раньше, чем в таблицу; запечатывание
    проверено записью с бюджетом без предела.

### T40. Размытие маски на заливке шейдером, счёт для текста и изображений

- **Что:** код принятого ADR-0455 §2, который сейчас не исполнен: путь с шейдером и фильтром
  маски составляет размытое покрытие с шейдером (сейчас размывает сплошной `paint.color`,
  `paths.rs:1056`); прямоугольник, скруглённый прямоугольник и круг с шейдером не теряют фильтр
  маски в `dispatch_shader` (`shapes.rs:176-187`); сигма маски под неравномерным масштабом идёт по
  осям (сейчас `max_scale` на обе, `paths.rs:1037`). Текст, изображения и вершины с фильтром маски
  ADR-0455 не покрывает: до своего ADR они рисуются без размытия, как сейчас, и считаются по
  правилу ADR-0306 §4 (`finite.rs`), а не роняют кадр. Текст краски не несёт (`DrawOp::Paragraph`
  без `Paint`), поэтому фильтр маски до текста не доходит и счёта для текста нет.
- **Проверка:** readback пути и формы с градиентом и размытием маски против свёртки
  (`a_shaded_path_is_its_gradient_times_its_blurred_coverage`,
  `a_shaded_shape_keeps_its_mask_blur`); обводки, овал, суперэллипс и линия с шейдером совпадают
  со своим размытием без шейдера (`a_shaded_stroke_keeps_its_blur_past_its_miters`,
  `a_shaded_oval_superellipse_and_line_keep_their_blur`); сигма линии и пути по осям, и при
  грубом текселе (`a_blurred_line_takes_its_sigma_per_axis`,
  `a_wide_path_blur_samples_each_axis_at_its_own_texel`, `each_axis_takes_its_own_sigma`);
  альфа и режим краски, `uv` фрагментной программы, круг нулевого радиуса, отрицательная
  обводка, почти вырожденное преобразование (`a_shaded_blur_keeps_its_paint_alpha_and_blend`,
  `a_blurred_fragment_program_keeps_its_uv_on_its_box`,
  `a_shaded_circle_of_no_radius_draws_as_without_its_blur`,
  `a_shaded_blur_of_a_negative_stroke_is_a_hairline`,
  `a_shaded_blur_under_a_nearly_singular_transform_renders`); каждое изображение, атлас, сетка
  вершин, дуга и двойной скруглённый прямоугольник с фильтром маски сохраняются и считаются один
  раз (`a_mask_filter_no_route_blurs_is_counted_once_and_its_draw_kept`,
  `an_image_and_a_mesh_with_a_mask_filter_draw_sharp_and_count_once`); область повреждения
  размытия (`a_mask_filter_extent_spreads_by_its_blur`).
- **Сделано:** краска с шейдером и фильтром маски у пути, линии, прямоугольника, скруглённого
  прямоугольника, скруглённого суперэллипса, круга и овала рисуется через
  `FramePainter::draw_mask_blurred_shader` (`painter/mask_blur.rs`): размытое покрытие белым в
  изолированный слой (`save_isolated_layer`: границы задают только размер слоя и не входят в
  отсечение), поверх шейдер в `SrcIn`, у фрагментной программы `uv` на её собственном прямоугольнике
  (`DrawBatcher::fill_past_box`), слой составляется режимом и альфой краски. Сигма размытия пути и
  линии идёт по осям устройства, по нормам строк линейной части
  (`GpuStateStack::device_blur_scales`, `ShadowTile` с сигмой, текселем и радиусом на ось).
  Изображение, атлас, сетка вершин, дуга и двойной скруглённый прямоугольник с фильтром маски
  сохраняются, рисуются без размытия и считаются в `RefusedOps::dropped_mask_filters`
  (`DrawOp::drops_mask_filter`). Область повреждения формы, линии, точек и пути с фильтром маски
  растёт на три сигмы и пиксель (`mask_blurred` в `command_ops.rs`). Обводка формы без шейдера,
  заливка формы не в `SrcOver` и формы под неконформным преобразованием уходят в размытие покрытия
  пути с сигмой по осям устройства и композицией покрытия `blend_porter_duff_covered` (ADR-0455 §2).

### T42. Цвет фона окна

- **Что:** код ADR-0469:
  - `SceneBackground` в опубликованной сцене (`Opaque` или `Transparent { fallback }`), выведенный
    средой UI из цвета окна (`WindowHandle::set_background`, `AppConfig::background`, тема
    `MaterialApp` и `CupertinoApp`) и опубликованного хостом `WindowState::backdrop`, который
    каждый хост ставит при любом пути к материалу;
  - каждая очистка кадра, блиты показа включительно, читает значение кадра вместо
    `frame/protocol.rs:26`; частичная очистка идёт своим конвейером без смешивания;
  - режим альфы выбирается один раз при подключении поверхности (сейчас `Auto`,
    `surface/slot.rs:763`), а прозрачный фон без `PreMultiplied` очищается в свой `fallback`.
- **До кода:** ловушки чтения ADR-0469; каждая держится названным тестом или комментарием:
  - режим альфы не меняется на живой поверхности: на DX12 `configure` держащей поверхности зовёт
    `ResizeBuffers` и сохраняет режим создания цепочки (wgpu-hal 31.0.1 `dx12/mod.rs:1153-1186`) →
    `alpha_mode_is_chosen_at_attach` и комментарий у выбора режима в `surface/slot.rs`;
  - `Inherit` и `PostMultiplied` не выбираются, `Opaque` проверяется по списку поверхности →
    `alpha_mode_is_chosen_at_attach`;
  - частичная очистка идёт своим конвейером, а не `BlendMode::Src`, чей край клипа требует
    dual-source blending →
    `transparent_background_clears_alpha_zero_on_full_and_partial_frames`;
  - блиты показа (`blit/copy.rs:300-318`, `blit/transform.rs:176-186`) очищают значением кадра, а
    не чёрным → комментарий у очистки в `blit/copy.rs` и тот же readback-тест;
  - `backdrop` ставит каждый хост на каждом пути: Win32 открывается на Mica без `SetMaterial`
    (`windows/window.rs:857-883`), расширения идут мимо команды, отказанный `SetMaterial` флаг не
    меняет → тест хоста из раздела подтверждения ADR-0469 и комментарий у
    `windows/window.rs` в месте применения Mica;
  - цвет окна не входит в `flui-platform`: `WindowControl` не называет типов рисования →
    комментарий у `WindowSource` в `flui-view/src/window_handle.rs`;
  - предупреждение о понижении один раз на подключённую поверхность, не на каждый `configure` →
    `downgraded_transparent_clears_to_fallback_once` и
    `a_window_clears_its_frames_to_the_background_its_surface_can_show`.
- **Проверка:** тесты, названные в разделе подтверждения ADR-0469; строки паритета окна с
  материалом на Windows 11 и macOS.
- **Сделано:** версия сцены несёт `SceneBackground` (`flui-layer`, `scene/background.rs`), смена
  его даёт `Full(BackgroundChanged)`
  (`a_background_change_is_a_patch_and_damages_the_whole_frame`); среда UI выводит его из цвета
  `WindowHandle` и `WindowState::backdrop` и просит кадр при смене любого
  (`background_change_publishes_and_damages_whole_frame`); хук смены фона идёт после записи
  состояния, и его паника ничего не теряет (`a_panicking_background_hook_loses_no_state`). Цвет
  ставят `AppConfig::background` через одну функцию всех раннеров
  (`a_configured_background_is_the_first_frame_s`), `WindowBackground`
  (`a_window_clears_to_the_colour_its_view_hands_it`) и темы
  (`the_window_clears_to_the_theme_surface`, `the_window_clears_to_the_scaffold_background`).
  Каждая очистка читает `frame::clear::ClearColor` кадра: полная, частичная
  (`replay::background_clear`, один треугольник под ножницами без смешивания, рисуется в проходе
  засева 4x-цели, так что частичный кадр остаётся в двух проходах:
  `a_frame_counts_the_gpu_work_it_encodes`; проход засева разрешается в цель, если первый
  элемент читает цель до своего разрешения:
  `a_destination_reading_first_draw_sees_the_damage_cleared`), офскрин, headless и блит показа
  окна (`transparent_background_clears_alpha_zero_on_full_and_partial_frames`,
  `a_mid_tone_background_clears_a_partial_frame_as_the_full_frame_does`,
  `opaque_background_and_headless_default`). Режим альфы выбирается при подключении по
  `SlotConfig::may_show_material`, который ставит доступность материала окна
  (`alpha_mode_is_chosen_at_attach`,
  `a_window_slot_shows_a_material_only_where_the_window_can_draw_one`); прозрачный фон без
  `PreMultiplied` очищается в `fallback`, предупреждение `background_downgraded` один раз на
  подключённую поверхность, флаг сбрасывает `WindowSlot::release`
  (`downgraded_transparent_clears_to_fallback_once`,
  `a_window_clears_its_frames_to_the_background_its_surface_can_show`). `backdrop` ставят Win32
  и AppKit чтением того, что рисует система, после каждой записи, headless по своей политике,
  остальные хосты `false` (`the_backdrop_follows_every_material_the_host_draws`, тесты
  `windows/backdrop.rs`); запись и повтор его сохраняют
  (`backdrop_snapshots_keep_their_wire_values_and_replay`). Протокол 0.50. Прозрачный кадр над Mica и материалом AppKit не прогонялся: строка паритета
  `backdrop-material-transparency-corners`.

### T41. Кэш текстур на учёте ADR-0461

- **Что:** вытеснение изображений и глифов проверяется поколением ADR-0461 §3 при сращивании
  записи, а не продвигает эпоху кэша записей (`FramePainter::follow_eviction`,
  `painter/memory.rs`), так что анимированное изображение больше не опустошает кэш записей
  каждый кадр; группы привязок изображений по ключу и поколению. Заряд кэша текстур, вытеснение
  по такту, старые первыми, и учёт страниц атласа построены в T13.
- **Проверка:** анимированное изображение 60 кадров при превышенном бюджете оставляет записи
  кэша записей; изображение, не рисованное дольше других, вытесняется первым; страница атласа в
  учёте.
- **Не здесь:** ключ без клона `Image` (пиксели CPU держит ключ) и загрузка больших изображений
  частями через кадры требуют решения о владельце пикселей и о том, что рисует кадр до конца
  загрузки; ни ADR-0461, ни ADR-0457 этого не решают.
- **Сделано:** `Generation` (`resources/generation.rs`) у записи кэша текстур, страницы атласа
  изображений и слота атласа глифов; запись кэша записей хранит поколение каждого изображения
  (`CachedImageDraw::generation`) и глифа (`glyph_placements`), сращивание сверяет их через
  `TextureCache::retain` и `GlyphAtlas::retain`. `MemoryHolder::follow_invalidation`,
  `Evicted::invalidates`, `bind_group_epoch` и `take_slots_lost` ушли; эпоха записей растёт
  только при смене источника шрифтов и панике растра. `ImageBindGroupCache` ключует привязку
  ключом и поколением, страницу `PageGeneration` (свой тип, не спутать с поколением записи);
  `FramePainter::follow_eviction` снимает привязки ушедших размещений. Исчерпанный счётчик
  поколений отказывает `TextureLoadError::GenerationsSpent(IdExhausted)`. Тесты в
  `tests/texture_generations.rs` идут через `RetainedCapture`:
  - `an_image_animated_over_a_full_budget_keeps_the_other_recordings`: 60 кадров нового
    изображения 300×300 при бюджете на полтора изображения, каждый кадр 8 попаданий и 1 запись,
    число записей кэша неизменно, изображение прошлого кадра вытеснено;
  - `the_image_not_drawn_longest_is_evicted_first`: из трёх изображений уходит второе, хотя
    первое загружено раньше;
  - `an_atlas_page_is_in_the_accounting_and_its_binding_goes_with_it`: значок 8×8 заряжает
    страницу 2048² целиком, заряд и общая группа привязки страницы уходят со страницей;
  - `a_recording_over_an_image_placed_again_records_again_and_draws_it`: значок атласа, чьи
    тексели занял другой значок, и отдельная текстура, загруженная заново, дают запись заново
    и красный пиксель;
  - `a_draw_of_another_placement_takes_no_texture`: `get_at` со старым поколением не отвечает;
  - `a_text_recording_records_again_once_its_glyphs_were_evicted_or_placed_again`: текст в
    кэше записей после сброса атласа глифов, с глифами, поставленными заново другим куском до
    него, и без, записывается заново и рисует как свежий рендерер;
  - `a_glyph_placed_again_takes_a_new_generation_and_a_grown_page_keeps_it`;
  - `image_bind_group_cache_shares_atlas_pages_and_keys_each_binding_by_generation`,
    `a_mint_never_hands_out_a_generation_twice`;
  - `an_evicted_images_bind_group_does_not_keep_its_texture_alive` держит, что вытеснение не
    двигает эпоху записей.

### T43. Глифы: цвет переднего плана COLR, выборка штрихов, рост атласа

- **Что:**
  - глиф COLR с индексом CPAL 0xFFFF берёт разрешённый цвет заливки прогона на обоих маршрутах
    (сейчас ключ поля расстояний не вызывает `with_foreground`, `record/batches/text.rs:178-182`,
    и прогон без цвета спана на маршруте сетки тоже, `display_list/paragraph.rs:429-432`; глиф
    рисуется серым `DEFAULT_FOREGROUND_RGBA`, `glyphs/colr.rs:36`);
  - уменьшение штриха эмодзи идёт фильтром по площади, а не билинейным по четырём отсчётам
    (`glyphs/bitmap.rs:134-175`: штрих 136 ppem при 16 px сжимается в 8,5 раза);
  - рост атласа копирует тексели (копией строк тени или `copy_texture_to_texture`), а не
    растеризует каждый живой глиф заново (`resources/glyph_atlas.rs:536-560`); тень CPU
    ограничена или уходит;
  - размер в ключе глифа на маршруте сетки идёт корзиной, чтобы анимация размера шрифта не
    давала новый ключ каждый кадр (`glyphs/key.rs:216`).
- **Проверка:** глиф COLR с цветом переднего плана под поворотом читает цвет прогона; эмодзи 16 px
  из штриха 136 ppem против эталона с фильтром площади; рост атласа 2048 → 4096 растеризует 0
  глифов; анимация размера 60 кадров растеризует не больше глифов, чем корзин.
- **Сделано:**
  - ключ цвета переднего плана ставит `FontRegistry::color_glyph_foreground` на обоих маршрутах и
    только глифу, чья раскраска COLR читает индекс 0xFFFF (обход графа раскраски, ответ хранится
    у грани); цвет в ключе непрозрачный, альфу прогона несёт экземпляр; тень ключа цвета не
    берёт → `a_colr_foreground_glyph_paints_in_its_runs_colour` (сетка и поле, цвет спана и
    абзаца, полупрозрачный цвет против прямоугольника того же цвета),
    `a_colour_animation_rasterizes_again_only_a_glyph_whose_paint_reads_the_foreground` (8
    цветов: грань без COLR, глиф COLR только с палитрой, затухание и тень растеризуются один
    раз, глиф с передним планом 8 раз), `a_colour_glyphs_shadow_is_its_coverage_in_the_shadows_colour`
    (вес тени равен весу глифа на альфу тени), `only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it`;
  - штрих меньше своего размера идёт фильтром площади, больший билинейно (`AxisTaps` в
    `glyphs/bitmap.rs`) → `a_strike_drawn_smaller_averages_the_texels_each_pixel_covers` (16 и
    20 px из 136 ppem в пределах 2/255 от эталона), `a_strike_drawn_larger_interpolates_between_its_texels`
    (13 и 24 px из 10 ppem);
  - рост страницы переносит строки тени CPU и ставит старый квадрат в грязные прямоугольники,
    которые `flush_uploads` пишет в новую текстуру до рисования кадра; тень ограничена
    `MAX_GLYPH_PAGE_DIMENSION`; повтор растеризации при росте удалён
    → `a_grow_to_4096_copies_every_slot_and_rasterizes_no_glyph` (на устройстве меньше 4096
    пропускается с причиной), `glyphs_placed_before_a_page_grows_draw_after_it` (страница масок
    и цветная страница, глифы, поставленные до роста, рисуются после него как без роста);
  - размер ключа даёт `GlyphKey::rounded_size` (шаг `GlyphKey::SIZE_STEP`, 1/4 px; размер меньше
    половины шага даёт 0, который растеризатор не рисует, как и прежде глиф такого размера не
    давал чернил) → `a_font_size_animation_rasterizes_one_glyph_per_size_step` (без корзины 60
    глифов на 33 шага), `a_key_rounds_its_size_to_the_step_and_a_size_under_half_a_step_draws_nothing`;
    тесты, читавшие размер ключа нарисованного глифа (`text_layout_pipeline.rs`,
    `owner_delivery.rs`, `text_frame.rs`, иконка в `flui-widgets/tests/text.rs`), сверяют его с
    `GlyphKey::rounded_size` размера прогона.
  Записи: состав ключа (шаг размера, передний план) в ADR-0416 §5 и ADR-0305; правило переднего
  плана и выборка штриха в ADR-0413 §2; рост атласа в ADR-0067 и ADR-0122. Принятая ADR-0471
  §2 ссылается на ADR-0413 §2. Каждый тест падает, когда строка его пункта возвращена к прежней.

### T44. 3D в 2D-кадре: удержанная сцена, точное составление

- **Статус:** сделана.
- **Что:** код ADR-0473: `Scene3d::content_hash`, ключ `SceneImageKey` (содержимое, логический и
  пиксельный размер, формат), поиск в `prepare_scene3d`, приём на втором рендере подряд, кэш
  образов у слота окна держателем `MemoryHolderKind::SceneImages` в классе кэша книги ADR-0461;
  осевая сцена на сетке устройства (в покое или при движении чистым сдвигом) на целых пикселях
  с `FilterMode::Nearest`, при движущемся масштабе, повороте или сдвиге осей линейно; поле
  `SpatialOp::opacity` удалено; все три места зажима (вьюпорт сцены, поверхность карточки,
  живая поверхность материала) считаются в `scene3d_viewports_clamped`.
- **До кода:** ловушки чтения ADR-0473; каждая держится названным тестом или комментарием:
  - частичный кадр, чьё повреждение не достаёт сцены, её не обходит; образ не освобождается
    в таком кадре → `a_still_scene_runs_no_pass_under_overlapping_damage`;
  - отпечаток `DrawOp::Texture` хэширует один id, поэтому сцена с внешней текстурой или 2D-списком
    не участвует → `a_scene_with_a_display_list_surface_is_never_kept`;
  - ключ без логического размера отдаёт образ со старым аспектом камеры →
    `a_new_logical_size_renders_again`;
  - пейнтер общий у окон, поэтому кэш у слота → `two_windows_keep_their_own_images`;
  - ключ ставится после удачной отправки, не при подготовке → `a_failed_frame_keys_nothing`;
  - текстура образа принадлежит кэшу, а не пулу: путь ошибки не возвращает её в пул, пока ключ
    на неё указывает → комментарий у выдачи образа в `scene3d/kept.rs`;
  - XOR равных отпечатков даёт ноль: свёрток отпечатков нет, ключ хранит хэш содержимого и
    сравнение `PartialEq` при попадании → `an_equal_rebuilt_scene_hits`;
  - после кадра с ошибкой GPU или раскруткой пейнтера нет, а образы у слотов остаются: книга,
    оставленная пейнтером, читает кэши слотов на месте, и `Critical` их освобождает →
    `a_torn_painter_leaves_the_kept_images_counted_and_reclaimable`.
- **Проверка:** тесты раздела подтверждения ADR-0473; строка `design.md` направления 24 о прямом
  пути переписана на эту запись.
- **Доказательство:** модуль `gpu_context/scene_image_tests.rs`:
  `a_still_scene_runs_no_pass_on_a_track_frame`,
  `a_still_scene_runs_no_pass_under_overlapping_damage`, `an_equal_rebuilt_scene_hits`,
  `a_changed_camera_renders_again`, `a_new_logical_size_renders_again`,
  `an_orbiting_scene_is_never_admitted`, `a_failed_frame_keys_nothing`,
  `an_unwound_frame_keys_nothing`, `an_incomplete_render_is_never_kept`,
  `a_scene_with_a_display_list_surface_is_never_kept`, `two_windows_keep_their_own_images`,
  `the_ledger_counts_the_kept_images_under_their_holder`,
  `a_budget_eviction_renders_the_scene_again`,
  `eviction_takes_the_image_used_longest_ago_across_slots`,
  `an_idle_image_ages_out_and_one_in_use_stays`,
  `a_torn_painter_leaves_the_kept_images_counted_and_reclaimable`,
  `a_detached_slots_images_retire_through_the_ledger`, `a_new_device_drops_the_kept_images`,
  `a_clamped_scene_is_counted_each_frame_and_warned_once`; модуль `scene3d/kept/tests.rs`:
  `a_key_collision_misses`, `a_scene_drawn_twice_in_a_frame_renders_once`; считывание
  `tests/scene3d_composite_readback.rs`: `an_axis_aligned_scene_composites_pixel_exact_at_rest`,
  `a_scene_under_a_device_scale_composites_pixel_exact_at_rest`,
  `a_sliding_scene_composites_pixel_exact`, `a_scene_under_a_moving_scale_composites_linear`,
  `a_scene_past_the_size_limit_composites_linear`, `a_kept_image_composites_what_its_render_drew`;
  строка `content_hash_follows_equality_and_every_builder` в
  `flui-painting/tests/scene3d_contract.rs`. Каждый тест падает, когда его строка возвращена к
  прежней. Комментарий у выдачи образа: `SceneImageCache::look_up` и `ResolvedImage::give_back`.

### T45. Одно покрытие полупрозрачного штриха

- **Что:** полупрозрачный штрих, пересекающий себя (петля пути, кривая с петлёй, пересекающиеся
  отрезки одного `PointMode::Lines`), смешивается в пересечении дважды: треугольники lyon
  перекрываются (тело 128, пересечение 192 из 255 при альфе 0,5; направление 14). Skia строит
  из штриха заливку по ненулевому правилу, Impeller рисует штрих с `kPreventOverdraw`. Варианты
  для записи: глубина на рисунок в проходе ADR-0454 (повтор глубины Impeller, триангуляция
  прежняя); трафарет на рисунок; штрих в заливку на CPU (lyon#982, не выпущен). Запись решает
  вместе с T1, так как проход и его вложения у T1.
- **Проверка:** readback петли пути, пересекающихся отрезков `Lines` и петли кубической кривой с
  альфой 0,5: пересечение равно телу в пределах 2/255, непрозрачный штрих без изменения числа
  проходов.

### T46. Тень формы по свёртке

- **Что:** тень прямоугольника, скругления и суперэллипса (`shaders/effects/shadow.wgsl`)
  есть свёртка формы с гауссианом. Острый угол даёт произведение двух краёв, а не 0,5.
  Формула и предел ошибки по замеру в ADR-0479.
- **Проверка:** readback тени прямоугольника, скругления и суперэллипса против свёртки на CPU:
  - карточка 40×40 при σ = 12;
  - плашка 10×10 при σ = 8;
  - острый угол;
  - поворот на 90° даёт ту же тень (flutter#192189).
  Допуск называет тест.
- **Сделано:** `blurredBoxCoverage` в `shadow.wgsl`: острый прямоугольник точно (произведение
  краёв), любой скруглённый угол интегрируется по восьми строкам (Уоллес) вдоль длинной стороны,
  их среднее умножено на точную массу протяжённости. Тень вставки освещает отверстие той же
  свёрткой. Варианты, источники по коммитам, ошибки и замер цены в ADR-0479.
  - Тесты `shape_shadow_readback.rs` сверяют readback со свёрткой в тесте; случаи, допуски и
    поломки, на которых каждый тест падает, названы в их документации.
  - `a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle` сверяет аналитический
    прямоугольник с тенью контура на всех пикселях, углы включены.
  - Цена: группа `shadow_fill` в `benches/render_throughput.rs`.
  - Ловушка: сдвиг приближён (ADR-0479 §3) → `a_sheared_shape_blurs_within_its_bound`.

### T47. Покрытие формы уже пикселя

- **Что:** прямоугольник уже пикселя по оси (`fit_edges` даёт `Thin`) и круг или овал меньше
  пикселя покрываются своей площадью, а не полосой `sdfToAlpha`, которая стремится к 0,5.
- **Проверка:** readback сумм покрытия против площади:
  - прямоугольник шириной 0,1, 0,3 и 0,7 пикселя под 0° и 17°;
  - круг радиуса 0,25 и 0,5 пикселя.
  Допуск 1/16.
- **Сделано.** Ось уже пикселя рисуется шириной в пиксель, покрытие умножается на долю площади;
  форма меньше двух пикселей по обеим осям смешивается с точкой: площадь, разложенная поровну
  по рамке формы на устройстве, не меньше пикселя на сторону (`spanInPixel`); полоса уже
  пикселя рисуется пиксель шириной около средней линии. `tests/thin_shape_coverage.rs` сверяет
  каждый пиксель с точной площадью в нём при четырёх фазах, прямо, в масштабе 0,5, под 17° и
  под 17° с масштабом 1,5 на 0,75. Цели:
  - сумма покрытия равна площади в пределах 1/16 и полууровня на задетый пиксель (не меньше
    четырёх);
  - пиксель отходит от своей площади не больше 8/27 пикселя (75,6 уровня): столько
    сглаживание в пиксель уже даёт острому углу формы шире пикселя;
  - форма от одного до трёх пикселей по длинной оси: сумма в пределах 1/3
    (`BLEND_SUM_TOLERANCE`): ступень smoothstep, взятая в центрах пикселей, отходит от точной
    площади на десятую пикселя в каждой строке, которую пересекает край, как у формы любого
    размера;
  - полоса в рамке уже `2 + ширина` пикселей идёт мозаикой: сумма в пределах 2/5, пиксель
    5/8 (`FOLDED_SUM_TOLERANCE`), потому что расширенный до пикселя штрих складывается и его
    треугольники смешиваются дважды (ADR-0454 §5).
  Формы: прямоугольники 0,02–0,7, линии 0,05 и 0,3, квадрат 0,3, скругления 0,7 и 0,6 с
  четырьмя разными круговыми и эллиптическими углами, суперэллипсы 0,6 на 24 и 0,8 на 0,8, штрихи 0,05–0,7
  скругления с четырьмя разными углами, штрихи и кольца рамок 0,6–3, круги 0,1–0,75, овалы 0,6
  на 0,2 и 1,4 на 0,4, прямоугольник 1,5 на 0,3, скругление и суперэллипс 1,6 на 0,6, тонкое
  скругление и круг через линейный, радиальный и угловой градиенты, картинку и программу
  фрагмента. Худшее на Direct3D 12: тонкие формы сумма −5,9 %…+5,1 % (крошечные формы
  дальше, в пределах полууровня на пиксель), пиксель 72,1 уровня; формы 1–3 пикселя
  +27,6 %; полосы мозаики −26,3 %…+28,8 %, пиксель 138,5 уровня. `main` до правки:
  прямоугольник 0,3 +143 %, круг 0,25 +284 %, круг 0,1 +1822 %, штрих 0,3 +32 %.
  Цена шейдера не измерена: перф-сценария с метками времени нет до T14 (T48).
- **Ловушки:**
  - новые имена `include/sdf.wgsl` видны программе фрагмента → `is_host_reserved_ident`
    в `flui-painting` и `a_program_declaring_any_host_name_is_refused_at_construction`;
  - круг в ранней глубине идёт `circle_compact_z.wgsl`, не `circle_instanced.wgsl` →
    `a_thin_circle_beside_a_square_takes_the_compact_circle_shader`;
  - тонкая скруглённая рамка в ранней глубине идёт `rect_rounded_z.wgsl` только с началом в
    (0, 0) устройства → `a_thin_rounded_box_at_the_origin_draws_alike_in_the_compact_rounded_shader`;
  - каждая сторона полосы, выросшей до пикселя, достаёт на пиксель в обе стороны, и поле видит
    только ближнюю → `band_sides_stay_apart` в `bands.rs` и
    `a_thin_band_is_an_instance_only_where_its_sides_stay_two_pixels_apart`;
  - без адаптера readback пропускается → шаг «GPU readbacks on Vulkan» в `ci.yml` запускает
    `engine_it` с `FLUI_REQUIRE_GPU`;
  - кольцо на сетке ADR-0425 §4 привязывается к целым пикселям и тонким не бывает → комментарий
    к размещениям в `a_band_thinner_than_a_pixel_covers_its_area`;
  - заливка без сглаживания сохраняет свой размер → `aliased` в `rect_instanced.wgsl`.
- **Не входит:** клип уже пикселя (`include/clip.wgsl`), дуги (`arc_instanced.wgsl`), тени
  (`effects/shadow.wgsl`, T46).

### T48. Цена SDF-шейдера

- **Что:** замер времени на GPU шейдеров прямоугольника, клипа и сеток градиентов: обе ветки
  `select` скругления и суперэллипса в `rect_instanced.wgsl`, три поля `clipAlpha` при
  `clip_id = 0` и `ellipticalRoundedBoxCoverage` на треугольниках сетки. Устранение неактивных
  веток без нарушения однородности производных и без роста числа конвейеров, плюс запись
  `fill_past_box` и `ShaderFillOp` без выделений в куче на тёплом кадре.
- **Проверка:** перф-сценарий с метками времени GPU до и после (`GpuTimestamps`), статическая
  проверка однородности производных по правилам WebGPU / Tint и тест нулевых выделений тёплого
  кадра.
- **Зависит от:** T14 (кольцо меток).
- **Сделано:**
  - `clipAlphaFromTable` (`include/clip_table.wgsl`) и `shape.wgsl` берут
    `screenDerivatives(world_pos)` на первой строке в однородном потоке, обходят чтение
    `clip_table` и расчёт полей при `clip_id = 0` и вычисляют в `clipAlpha` (`include/clip.wgsl`)
    только выбранный `clip_kind` (`1` круговое скругление, `2` суперэллипс, `3` эллиптическое
    скругление) без нормали при `Clip::HardEdge`;
  - `rect_instanced.wgsl` берёт `screenDerivatives(p)` и `clipAlphaFromTable` до ветвлений по
    `aliased`, `band` и `is_superellipse`, а `subpixelShape` (`include/sdf.wgsl`) пропускает
    обращение якобиана 2x2 и `spanInPixel` при `point_weight <= 0` (любая форма от двух пикселей
    устройства по длинной оси);
  - `gradientEdgeCoverage` (`include/coverage.wgsl`), `image_shader.wgsl` и
    `fragment_program_host.wgsl` возвращают `1.0` для сеток до вызова
    `ellipticalRoundedBoxCoverage`;
  - замер `GpuFrameTime` на NVIDIA GeForce RTX 3070 Ti (Dx12, `1920x1080`, `2 000` фигур, `30`
    кадров после `5` кадров прогрева, `sdf_fragment_workloads_publish_gpu_timestamps` с
    `FLUI_SDF_BENCH_FULL=1`, пресеты в `sdf_workload_presets_match_documented_bars`):
    - `rect_instanced_clip_id_0`: медиана `162 481,2 мкс` до и `83 716,1 мкс` после (`-48,5%`,
      `1,94x`);
    - `rect_instanced_circular_clip`: медиана `179 577,9 мкс` до и `95 693,8 мкс` после (`-46,7%`,
      `1,88x`);
    - `linear_gradient_mesh_triangles`: медиана `126 887,9 мкс` до и `50 154,5 мкс` после
      (`-60,5%`, `2,53x`);
    отдельные ключи конвейеров для суперэллипса и клипа не понадобились, бюджет конвейеров остался
    `24` при старте и `196` всего;
  - тест `every_implicit_derivative_runs_in_tint_uniform_control_flow` (`shaders.rs`) проверяет все
    собранные фрагментные шейдеры по строгим правилам WebGPU / Chromium Tint (`@interpolate(flat)`
    неоднороден, `discard` и неоднородный ранний выход делают хвост неоднородным);
  - `DrawBatcher::fill_past_box`, `ShaderFillMesh::PastBox` и встроенный
    `DrawItem::ShaderFill(ShaderFillOp)` записываются на стеке без выделений в куче
    (`warm_clipped_fragment_program_and_fill_past_box_allocate_nothing`: `0` выделений, `0` байт,
    `0` сборок конвейеров в кадре).

### T49. Аналитический штрих с эллиптическими углами

- **Что:** штрих скругления с эллиптическими углами и `draw_drrect` с эллиптическим внешним
  контуром рисуются аналитическим экземпляром, а не тесселяцией (`record/batches/shapes.rs`,
  `bands.rs`), как обещает ADR-0427. Суперэллипс с эллиптическими углами берёт тот же путь или
  остаётся контуром с записью в `docs/gaps.md`. Запись ADR-0427 §1 в `docs/gaps.md` перестаёт
  называть эти случаи.
- **Проверка:** readback штриха и рамки с четырьмя независимыми эллиптическими углами под
  поворотом и неравным масштабом против эталона контура (AGENTS.md, «Review guidelines»).
- **Сделано:** `EllipticalRectInstance` (148 байт) рисует заливку, штрих по центру контура и
  вложенное кольцо как покрытие ближнего края минус покрытие дальнего; поле эллиптического угла
  стало евклидовым расстоянием по обе стороны контура (`ellipseNearestPoint`, касательная к дуге
  рядом с узким углом). Маршрут в `record/batches/elliptical_rings.rs`; решение в ADR-0427 §1.
  - Тесты `elliptical_stroke_readback.rs` сверяют каждый пиксель с точным контуром в `f64` при
    четырёх фазах, прямо, под неравным масштабом сетки, под поворотом и под поворотом с неравным
    масштабом: `an_elliptical_stroke_covers_the_points_within_half_its_width_of_the_contour`,
    `an_elliptical_border_is_the_outer_box_less_the_inner_one`,
    `a_ring_with_unequal_sides_and_corners_is_the_outer_box_less_the_inner_one`,
    `a_hard_edged_stroke_and_ring_cover_the_pixels_whose_centres_are_ink`,
    `an_elliptical_fill_covers_its_box`, `an_elliptical_clip_cuts_at_its_box` (`clip.wgsl`),
    `an_elliptical_gradient_fill_covers_its_box`,
    `an_eccentric_stroke_covers_the_points_within_half_its_width_of_the_contour` (углы до 31:1),
    `a_clipped_elliptical_stroke_covers_the_clip_less_the_rest` и
    `a_clipped_elliptical_ring_covers_the_clip_less_the_rest` (ножницы и скруглённый клип);
    `thin_elliptical_borders_land_where_the_grid_fits_their_edges` держит рамки шириной 1, 2 и 0,4
    пикселя на сетке с правилом пикселя внутрь из `fit_ring`. Допуски и их вывод названы в тесте.
  - `elliptical_strokes_and_nested_rings_draw_as_one_instance` держит, что уходит с тесселяции:
    штрих со всеми скруглёнными углами или с круглым стыком, вложенное кольцо; квадратный угол
    под митрой и невложенное кольцо остаются контуром.
  - Суперэллипс с эллиптическими углами остаётся контуром: запись ADR-0427 §1 в `docs/gaps.md`.
  - Ловушка: окрестность острого угла (квадратный угол кольца, угол отверстия штриха) покрыта
    одной дистанцией, а не площадью → `SHARP_TOLERANCE` в `elliptical_stroke_readback.rs`.
  - Ловушка: штрих уже пикселя рисуется полосой `bandCoverage`, чьи стороны сливаются в малом
    боксе → `band_sides_stay_apart` в `try_record_elliptical_stroke`, случай `turned_stroke` в
    `elliptical_strokes_and_nested_rings_draw_as_one_instance`.
  - Ловушка: `rrect_strictly_nests` консервативна, и кольцо, которое она не признаёт
    вложенным, уходит в тесселяцию → `elliptical_strokes_and_nested_rings_draw_as_one_instance`.
  - Ловушка: вывернутый или нечисловой бокс записал бы ошибку геометрии, а ширина, которую сетка
    или приведение к `f32` обнулили, рисовалась бы заливкой → проверки в
    `try_record_elliptical_stroke`, тесты `draws_an_elliptical_instance_cannot_draw_keep_their_routes`
    и `a_stroke_too_thin_for_the_instance_does_not_fill_its_box`.
  - Ловушка: поле угла ветвится по фрагменту, а Tint допускает производную только в однородном
    потоке → `ScreenDerivatives` в `include/sdf.wgsl`: каждый шейдер берёт производные до первой
    такой ветви и до клипа.
