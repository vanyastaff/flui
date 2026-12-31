// Lays out each case of ../../viewports.json and writes ../../viewport_layout.json: where a
// viewport of Flutter's puts its slivers and what each sliver answers. See ../README.md.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'slivers.dart';

void main() {
  final Map<String, dynamic> corpus =
      jsonDecode(File('../viewports.json').readAsStringSync()) as Map<String, dynamic>;

  testWidgets('every viewport is laid out and written', (WidgetTester tester) async {
    expect(FlutterVersion.version, corpus['flutter']);
    final List<dynamic> answered = <dynamic>[];
    for (final dynamic each in corpus['cases'] as List<dynamic>) {
      final Map<String, dynamic> case_ = each as Map<String, dynamic>;
      final SliverCase builder = SliverCase();
      final GlobalKey viewport = GlobalKey();
      await tester.pumpWidget(builder.viewport(case_, viewport));
      final Object? error = tester.takeException();
      expect(error, isNull, reason: '${case_['name']}: $error');
      final RenderObject root = viewport.currentContext!.findRenderObject()!;
      answered.add(<String, dynamic>{
        ...case_,
        'layout': <List<double>>[
          for (final GlobalKey key in builder.keys)
            ..._rows(key.currentContext!.findRenderObject()!, root),
        ],
      });
      await tester.pumpWidget(const SizedBox());
    }
    final String text = const JsonEncoder.withIndent(' ')
        .convert(<String, dynamic>{'flutter': corpus['flutter'], 'cases': answered});
    File('../viewport_layout.json').writeAsStringSync('$text\n');
  });
}

/// The rows of a node: a sliver's place and answers, then the items it laid out itself; or a
/// box's place and size. A box off the screen has no row, and a sliver that paints nothing no
/// place.
List<List<double>> _rows(RenderObject node, RenderObject root) {
  final Offset at = MatrixUtils.transformPoint(node.getTransformTo(root), Offset.zero);
  if (node is RenderBox) {
    return <List<double>>[
      if ((at & node.size).overlaps(Offset.zero & screen))
        <double>[at.dx, at.dy, node.size.width, node.size.height],
    ];
  }
  if (node is RenderSliverEdgeInsetsPadding && node.child is RenderSliverFillViewport) {
    // The pages stand in a padding that `padEnds` fills, and is empty here.
    return _rows(node.child!, root);
  }
  final SliverGeometry answer = (node as RenderSliver).geometry!;
  final Offset shown = answer.paintExtent > 0 ? at : Offset.zero;
  final List<List<double>> rows = <List<double>>[
    <double>[
      shown.dx,
      shown.dy,
      answer.scrollExtent,
      answer.paintExtent,
      answer.paintOrigin,
      answer.layoutExtent,
      answer.hitTestExtent,
      answer.cacheExtent,
    ],
  ];
  if (node is RenderSliverMultiBoxAdaptor) {
    for (RenderBox? item = node.firstChild; item != null; item = node.childAfter(item)) {
      for (final List<double> row in _rows(item, root)) {
        rows.add(<double>[node.indexOf(item).toDouble(), ...row]);
      }
    }
  }
  return rows;
}

