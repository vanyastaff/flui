# widget-gallery: задачи

- **Статус:** исполнение; требования и дизайн утверждены 2026-12-02
- **Дата:** 2026-12-02
- **Требования:** [requirements.md](requirements.md); дизайн: [design.md](design.md)

Одна задача есть одна ветка и один запрос. Задача WG2 и дальше названа списками
`[<каталог>.pending]` в `examples/gallery/coverage.toml`, которые она опустошает: имена и их
число живут там. Две такие задачи не правят общих строк, кроме `mod.rs` каталога, куда новая
семья добавляет по алфавиту строку `mod` и строку списка семей, поэтому они идут параллельно.
Виды, названные в «Вне рамок» требований, ждут формы истории и в эти задачи не входят.

| # | Задача | Списки `pending` | Владеет | Статус |
|---|---|---|---|---|
| WG1 | Пакет, оболочка, тест покрытия, сценарии, страницы семей layout, flex, stack, wrap и первые страницы Material и Cupertino | | `examples/gallery/`, ADR-0409, эта спека | сделана |
| WG2 | `flui::widgets`: остаток вёрстки | `layout`, `flex`, `stack` | `src/pages/widgets/{layout,flex,stack}/` | сделана |
| WG3 | `flui::widgets`: отрисовка и обрезка | `paint`, `clip`, `physical_model` | `src/pages/widgets/{paint,clip}/` | сделана |
| WG4 | `flui::widgets`: текст, иконки, изображения | `text`, `icon`, `image`; история `BoxDecoration::image` на странице `DecoratedBox`. У `Image::file`, `Image::asset` и `Image::network` истории нет: путь, ключ ресурса и адрес разрешает хост, а файла, набора ресурсов и сети, доступных на каждой цели и в тесте без окна, у галереи нет (комментарий модуля страницы `Image`) | `src/pages/widgets/{text,icon,image}/` | сделана |
| WG5 | `flui::widgets`: неявные анимации, переходы, motion | `animated`, `transitions`, `motion` | `src/pages/widgets/{animated,transitions,motion}/` | не начата |
| WG6 | `flui::widgets`: жесты, фокус, действия, перетаскивание, элементы управления | `interaction`, `controls`, `swipe`, `reorderable`, `magnifier` | `src/pages/widgets/{interaction,controls}/` | не начата |
| WG7 | `flui::widgets`: прокрутка и сливеры | `scroll` | `src/pages/widgets/scroll/` | не начата |
| WG8 | `flui::widgets`: формы, контекстное меню, построители по данным | `form`, `context_menu`, `async_builders`, `value_listenable_builder` | `src/pages/widgets/{form,builders}/` | не начата |
| WG9 | `flui::widgets`: навигация, оверлеи, приложение, локализация, семантика | `navigator`, `router`, `overlay`, `app`, `localization`, `semantics` | `src/pages/widgets/{navigation,app,semantics}/` | не начата |
| WG10 | `flui::material` | все списки `[material.pending]` | `src/pages/material/` | не начата |
| WG11 | `flui::cupertino` | все списки `[cupertino.pending]` | `src/pages/cupertino/` | не начата |
| WG13 | Первые страницы показывают не каждую опцию своего вида (G6): `CupertinoButton` без `padding`, `foreground_color`, `disabled_color`, `minimum_size`, `pressed_opacity`, `alignment`, `on_long_press`; `Container` без `decoration`, `constraints`, `transform`. Пройти страницы WG1 по публичным методам вида и дописать истории | | страницы WG1 | не начата |
| WG12 | `pending` пуст: удалить таблицы `pending` и их чтение, записать `Implemented` в ADR-0409. Слово `pending` найти поиском по `AGENTS.md`, ADR-0409, `examples/README.md`, `docs/gaps.md`, строке журнала изменений и шапке `coverage.toml` и убрать правило там, где оно названо. Запуск в окне, если он ещё не сделан, записать строкой в `crates/flui-native/platform-parity.toml`. Удалить спеку | | `coverage.toml`, `tests/coverage.rs`, названные документы | не начата |

## Проверка WG1

- `cargo test -p flui-gallery`: тесты `tests/coverage.rs` и `tests/pages.rs` проходят.
- `cargo clippy -p flui-gallery --all-targets --locked -- -D warnings`: чисто.
- В окне галерея не запускалась: в облачной сессии нет GPU. Нужен запуск
  `cargo run -p flui-gallery` на машине владельца.
