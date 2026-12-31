# Flutter's layout and hit corpus

Each test lays out the cases of a file in Flutter and writes Flutter's answers beside it: the layouts
as the cases, each with its `layout`, and the hits by the name of the case. `flui-objects`' harness
holds FLUI to them.

| Test | Cases | Writes | Read by |
|------|-------|--------|---------|
| `test/layout_corpus_test.dart` | `../cases.json`, trees of boxes under constraints | `../layout.json`: the offset from the case's root and the size of every node, a node before its children | `every_corpus_case_lays_out_as_flutter_does` |
| `test/viewport_corpus_test.dart` | `../viewports.json`, slivers in a scrolled viewport | `../viewport_layout.json`: the place and the geometry of every sliver, and of the boxes on the screen | `every_viewport_of_the_corpus_lays_out_as_flutter_does` |
| `test/hit_corpus_test.dart` | `../hits.json`, trees of boxes that change what a point hits | `../hit_paths.json`: for each point of a grid over the root, the boxes on the path and the point as each sees it | `every_point_of_a_box_hits_what_it_hits_in_flutter` |
| `test/hit_corpus_test.dart` | `../viewports.json` | `../viewport_hits.json`: the same for the boxes the slivers hold, or `null` where Flutter hits a box elsewhere than it paints it | `every_point_of_a_viewport_hits_what_it_hits_in_flutter` |

`boxes.dart` and `slivers.dart` build the widget of each kind of node; `hits_of.dart` reads a hit back.

Run them with the Flutter the cases name, from this directory:

```sh
flutter test
```

A test refuses another Flutter. The SDK runs headless on Linux, a cloud session included, from
the official archive:
`https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_3.50.4-stable.tar.xz`.
There `CI=true flutter pub get --offline` finds the packages in the archive.

A new Flutter release gets its own directory, `flutter-<version>/`, with the cases copied and the
files written again; the old directory goes with it.
