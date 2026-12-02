# widget-gallery: задачи

- **Статус:** исполнение; требования и дизайн утверждены 2026-12-02
- **Дата:** 2026-12-02
- **Требования:** [requirements.md](requirements.md); дизайн: [design.md](design.md)

Одна задача есть одна ветка и один запрос. Задачи WG2 и дальше не пересекаются по файлам,
кроме одной строки в `mod.rs` каталога и удаляемых строк `coverage.toml`, и могут идти
параллельно. Какие имена ещё без страницы, говорит `examples/gallery/coverage.toml`.

| # | Задача | Владеет | Статус |
|---|---|---|---|
| WG1 | Пакет, оболочка, тест покрытия, сценарии, страницы семей layout, flex, stack, wrap и первые страницы Material и Cupertino | `examples/gallery/`, ADR-0409, эта спека | сделана |
| WG2 | `flui::widgets`: остаток вёрстки (Baseline, IgnoreBaseline, Flex, Flow, ListBody, OverflowBar, OverflowBox, SizedOverflowBox, PreferredSize, Table, LayoutBuilder, пользовательские раскладки, DirectionalPositioned) | `src/pages/widgets/{layout,flex,stack}/` | не начата |
| WG3 | `flui::widgets`: отрисовка и обрезка (paint, clip, physical_model, transform, opacity) | `src/pages/widgets/{paint,clip}/` | не начата |
| WG4 | `flui::widgets`: текст, иконки, изображения | `src/pages/widgets/{text,icon,image}/` | не начата |
| WG5 | `flui::widgets`: неявные анимации, переходы, motion | `src/pages/widgets/{animated,transitions,motion}/` | не начата |
| WG6 | `flui::widgets`: жесты, фокус, действия и сочетания клавиш, перетаскивание | `src/pages/widgets/interaction/` | не начата |
| WG7 | `flui::widgets`: прокрутка и сливеры, карусель, обновление потягиванием | `src/pages/widgets/scroll/` | не начата |
| WG8 | `flui::widgets`: формы, ввод текста, выделение, контекстное меню | `src/pages/widgets/{form,editing}/` | не начата |
| WG9 | `flui::widgets`: навигация, оверлеи, герои, приложение, локализация, семантика, окно | `src/pages/widgets/{navigation,app,semantics}/` | не начата |
| WG10 | `flui::material`: все 50 оставшихся видов | `src/pages/material/` | не начата |
| WG11 | `flui::cupertino`: все 8 оставшихся видов | `src/pages/cupertino/` | не начата |
| WG12 | Списки `pending` пусты: удалить их и их чтение, записать `Implemented` в ADR-0409, удалить спеку | `coverage.toml`, `tests/coverage.rs` | не начата |

## Проверка WG1

- `cargo test -p flui-gallery`: 7 тестов проходят (`every_catalog_export_is_shown_or_classified`,
  `the_root_reader_reads_named_items_and_refuses_the_rest`,
  `every_page_has_a_unique_slug_and_something_to_show`,
  `every_page_opens_at_its_route_and_settles`, `a_route_with_no_page_says_so`,
  `the_home_opens_a_page_and_back_returns_to_it`, `the_home_builds_only_the_rows_it_shows`).
- `cargo clippy -p flui-gallery --all-targets --locked -- -D warnings`: чисто.
- В окне галерея не запускалась: в облачной сессии нет GPU. Нужен запуск
  `cargo run -p flui-gallery` на машине владельца.
