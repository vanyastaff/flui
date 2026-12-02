# Flutter's layout corpus

`test/layout_corpus_test.dart` lays out each case of `../cases.json` in Flutter and writes
`../layout.json`: the cases as they are, each with Flutter's answer, the offset from the case's
root and the size of every node in the order the case lists them (a node, then its children).
Once the file is committed, `flui-objects`' harness holds FLUI's layout of each case to it
(`every_corpus_case_lays_out_as_flutter_does`, ignored until then).

Run it on a machine with Flutter 3.50.1, from this directory, in PowerShell:

```powershell
$version = (flutter --version --machine | ConvertFrom-Json).frameworkVersion
flutter test --dart-define=FLUTTER_VERSION=$version test/layout_corpus_test.dart
```

The test refuses another Flutter than the one `../cases.json` names. A new Flutter release gets
its own directory, `flutter-<version>/`, with the cases copied and the file written again.
