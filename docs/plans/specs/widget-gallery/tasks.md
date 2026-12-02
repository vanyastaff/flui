# widget-gallery: задачи

- **Статус:** исполнение; требования и дизайн утверждены 2026-12-02
- **Дата:** 2026-12-02
- **Требования:** [requirements.md](requirements.md); дизайн: [design.md](design.md)

Одна задача есть одна ветка и один запрос. Задача WG2 и дальше названа списками
`[<каталог>.pending]` в `examples/gallery/coverage.toml`, которые она опустошает: имена и их
число живут там. Две такие задачи не правят общих строк, кроме `mod.rs` каталога, куда новая
семья добавляет одну строку, поэтому они идут параллельно.

| # | Задача | Списки `pending` | Владеет | Статус |
|---|---|---|---|---|
| WG1 | Пакет, оболочка, тест покрытия, сценарии, страницы семей layout, flex, stack, wrap и первые страницы Material и Cupertino | | `examples/gallery/`, ADR-0409, эта спека | сделана |
| WG2 | `flui::widgets`: остаток вёрстки | `layout`, `flex`, `stack` | `src/pages/widgets/{layout,flex,stack}/` | не начата |
| WG3 | `flui::widgets`: отрисовка и обрезка | `paint`, `clip`, `physical_model` | `src/pages/widgets/{paint,clip}/` | не начата |
| WG4 | `flui::widgets`: текст, иконки, изображения | `text`, `icon`, `image` | `src/pages/widgets/{text,icon,image}/` | не начата |
| WG5 | `flui::widgets`: неявные анимации, переходы, motion | `animated`, `transitions`, `motion` | `src/pages/widgets/{animated,transitions,motion}/` | не начата |
| WG6 | `flui::widgets`: жесты, фокус, действия, перетаскивание, элементы управления | `interaction`, `controls`, `swipe`, `reorderable`, `magnifier` | `src/pages/widgets/{interaction,controls}/` | не начата |
| WG7 | `flui::widgets`: прокрутка и сливеры | `scroll` | `src/pages/widgets/scroll/` | не начата |
| WG8 | `flui::widgets`: формы, контекстное меню, построители по данным | `form`, `context_menu`, `async_builders`, `value_listenable_builder` | `src/pages/widgets/{form,builders}/` | не начата |
| WG9 | `flui::widgets`: навигация, оверлеи, приложение, локализация, семантика | `navigator`, `router`, `overlay`, `app`, `localization`, `semantics` | `src/pages/widgets/{navigation,app,semantics}/` | не начата |
| WG10 | `flui::material` | все списки `[material.pending]` | `src/pages/material/` | не начата |
| WG11 | `flui::cupertino` | все списки `[cupertino.pending]` | `src/pages/cupertino/` | не начата |
| WG12 | `pending` пуст: удалить таблицы `pending`, `tests/pending_ceiling.txt` и их чтение, записать `Implemented` в ADR-0409 и убрать из его §3, из `examples/README.md`, из строки журнала изменений, из `docs/gaps.md` и из `docs/extending.md` то, что говорит о `pending`, удалить спеку | | `coverage.toml`, `tests/coverage.rs`, названные документы | не начата |

## Проверка WG1

- `cargo test -p flui-gallery`: тесты `tests/coverage.rs` и `tests/pages.rs` проходят.
- `cargo clippy -p flui-gallery --all-targets --locked -- -D warnings`: чисто.
- В окне галерея не запускалась: в облачной сессии нет GPU. Нужен запуск
  `cargo run -p flui-gallery` на машине владельца.
