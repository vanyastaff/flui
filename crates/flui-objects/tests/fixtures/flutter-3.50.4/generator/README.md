# Flutter's layout corpus

`test/layout_corpus_test.dart` lays out each case of `../cases.json` in Flutter and writes
`../layout.json`: the cases as they are, each with Flutter's answer, the offset from the case's
root and the size of every node in the order the case lists them (a node, then its children).
`flui-objects`' harness holds FLUI's layout of each case to it
(`every_corpus_case_lays_out_as_flutter_does`).

Run it with the Flutter `../cases.json` names, from this directory:

```sh
flutter test test/layout_corpus_test.dart
```

The test refuses another Flutter. The SDK runs headless on Linux, a cloud session included, from
the official archive:
`https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_3.50.4-stable.tar.xz`.
There `CI=true flutter pub get --offline` finds the packages in the archive.

A new Flutter release gets its own directory, `flutter-<version>/`, with the cases copied and the
file written again; the old directory goes with it.
