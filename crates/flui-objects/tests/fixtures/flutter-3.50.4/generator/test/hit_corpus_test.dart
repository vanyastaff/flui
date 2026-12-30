// Asks Flutter what a grid of points hits in each case of ../../hits.json and of
// ../../viewports.json, and writes ../../hit_paths.json and ../../viewport_hits.json. See
// ../README.md.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'boxes.dart';
import 'hits_of.dart';
import 'slivers.dart';

void main() {
  testWidgets('every box is asked what its points hit', (WidgetTester tester) async {
    await _write(tester, 'hits.json', 'hit_paths.json', (Map<String, dynamic> case_) async {
      final List<GlobalKey> keys = <GlobalKey>[];
      final Widget tree = boxOf(case_['tree'] as Map<String, dynamic>, keys);
      final Map<String, dynamic> c = case_['constraints'] as Map<String, dynamic>;
      await tester.pumpWidget(Directionality(
        textDirection: TextDirection.ltr,
        child: OverflowBox(
          alignment: Alignment.topLeft,
          minWidth: number(c['minWidth']),
          maxWidth: bound(c['maxWidth']),
          minHeight: number(c['minHeight']),
          maxHeight: bound(c['maxHeight']),
          child: tree,
        ),
      ));
      return (keys.first, (RenderBox root, Offset point) => hitsOf(keys, point));
    });
  });

  testWidgets('every viewport is asked what its points hit', (WidgetTester tester) async {
    await _write(tester, 'viewports.json', 'viewport_hits.json', (Map<String, dynamic> case_) async {
      final SliverCase slivers = SliverCase();
      final GlobalKey viewport = GlobalKey();
      await tester.pumpWidget(slivers.viewport(case_, viewport));
      return (viewport, (RenderBox root, Offset point) => boxHitsOf(root, slivers.keys, point));
    });
  });
}

/// How a case that is laid out is asked: the key of its root, and what a point of the root hits.
typedef _Asked = (GlobalKey, List<List<double>>? Function(RenderBox root, Offset point));

/// Lays out each case of the file `cases` by `layOut` and writes what a grid of points hits to the
/// file `answers`, a line for each point: `[x, y, hits]`. The grid ends 15 pixels outside the root.
Future<void> _write(WidgetTester tester, String cases, String answers,
    Future<_Asked> Function(Map<String, dynamic> case_) layOut) async {
  final Map<String, dynamic> corpus =
      jsonDecode(File('../$cases').readAsStringSync()) as Map<String, dynamic>;
  expect(FlutterVersion.version, corpus['flutter'], reason: 'run the Flutter the cases name');
  final List<String> written = <String>[];
  for (final dynamic each in corpus['cases'] as List<dynamic>) {
    final Map<String, dynamic> case_ = each as Map<String, dynamic>;
    final (GlobalKey key, List<List<double>>? Function(RenderBox, Offset) ask) =
        await layOut(case_);
    final Object? error = tester.takeException();
    expect(error, isNull, reason: '${case_['name']}: $error');
    final RenderBox root = key.currentContext!.findRenderObject()! as RenderBox;
    const int across = 8;
    const int down = 6;
    final List<String> points = <String>[
      for (int y = 0; y < down; y++)
        for (int x = 0; x < across; x++)
          if (Offset(
            ((root.size.width + 30) * (x + 0.5) / across).floorToDouble() - 14.75,
            ((root.size.height + 30) * (y + 0.5) / down).floorToDouble() - 14.75,
          )
              case final Offset point)
            jsonEncode(<dynamic>[point.dx, point.dy, ask(root, point)]),
    ];
    written.add('{"name": ${jsonEncode(case_['name'])}, "points": [\n  ${points.join(',\n  ')}\n ]}');
    await tester.pumpWidget(const SizedBox());
  }
  File('../$answers').writeAsStringSync(
      '{"flutter": ${jsonEncode(corpus['flutter'])}, "cases": [\n ${written.join(',\n ')}\n]}\n');
}
