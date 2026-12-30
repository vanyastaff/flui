// Lays out each case of ../../viewports.json and writes ../../viewport_layout.json: where a
// viewport of Flutter's puts its slivers and what each sliver answers. See ../README.md.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

const Size _screen = Size(300, 200);

void main() {
  final Map<String, dynamic> corpus =
      jsonDecode(File('../viewports.json').readAsStringSync()) as Map<String, dynamic>;

  testWidgets('every viewport is laid out and written', (WidgetTester tester) async {
    expect(FlutterVersion.version, corpus['flutter']);
    final List<dynamic> answered = <dynamic>[];
    for (final dynamic each in corpus['cases'] as List<dynamic>) {
      final Map<String, dynamic> case_ = each as Map<String, dynamic>;
      final AxisDirection direction = AxisDirection.values.byName(case_['direction'] as String);
      final _Builder builder = _Builder(axisDirectionToAxis(direction) == Axis.horizontal);
      final List<Widget> slivers = builder.all(case_['slivers']);
      final int? center = case_['center'] as int?;
      final GlobalKey viewport = GlobalKey();
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: Align(
            alignment: Alignment.topLeft,
            child: SizedBox.fromSize(
              size: _screen,
              child: Viewport(
                key: viewport,
                axisDirection: direction,
                crossAxisDirection: builder.horizontal ? AxisDirection.down : AxisDirection.right,
                offset: ViewportOffset.fixed(_number(case_['offset'])),
                center: center == null ? null : slivers[center].key,
                slivers: slivers,
              ),
            ),
          ),
        ),
      );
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

double _number(dynamic value) => (value as num).toDouble();

double? _maybe(dynamic value) => value == null ? null : _number(value);

/// The rows of a node: a sliver's place and answers, then the items it laid out itself; or a
/// box's place and size. A box off the screen has no row, and a sliver that paints nothing no
/// place.
List<List<double>> _rows(RenderObject node, RenderObject root) {
  final Offset at = MatrixUtils.transformPoint(node.getTransformTo(root), Offset.zero);
  if (node is RenderBox) {
    return <List<double>>[
      if ((at & node.size).overlaps(Offset.zero & _screen))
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

/// Builds the widgets of a case, a key for each node: a sliver before what it holds, the order
/// the answers are listed in.
class _Builder {
  _Builder(this.horizontal);

  final bool horizontal;
  final List<GlobalKey> keys = <GlobalKey>[];

  GlobalKey _key() {
    final GlobalKey key = GlobalKey();
    keys.add(key);
    return key;
  }

  Widget _box(dynamic extent, [Key? key]) => horizontal
      ? SizedBox(key: key, width: _number(extent))
      : SizedBox(key: key, height: _number(extent));

  List<Widget> all(dynamic nodes) => <Widget>[
    for (final dynamic node in nodes as List<dynamic>) sliver(node as Map<String, dynamic>),
  ];

  Widget _track(Map<String, dynamic> slot) {
    final double? most = _maybe(slot['maxExtent']);
    final Map<String, dynamic> child = slot['child'] as Map<String, dynamic>;
    if (most != null) {
      return SliverConstrainedCrossAxis(key: _key(), maxExtent: most, sliver: sliver(child));
    }
    return SliverCrossAxisExpanded(flex: (slot['flex'] ?? 1) as int, sliver: sliver(child));
  }

  Widget sliver(Map<String, dynamic> node) {
    final GlobalKey key = _key();
    switch (node['kind'] as String) {
      case 'Adapter':
        return SliverToBoxAdapter(key: key, child: _box(node['extent'], _key()));
      case 'Pinned':
        return PinnedHeaderSliver(key: key, child: _box(node['extent'], _key()));
      case 'Padding':
        return SliverPadding(
          key: key,
          padding: EdgeInsets.fromLTRB(
            _number(node['left']),
            _number(node['top']),
            _number(node['right']),
            _number(node['bottom']),
          ),
          sliver: sliver(node['child'] as Map<String, dynamic>),
        );
      case 'MainAxisGroup':
        return SliverMainAxisGroup(key: key, slivers: all(node['children']));
      case 'CrossAxisGroup':
        return SliverCrossAxisGroup(
          key: key,
          slivers: <Widget>[
            for (final dynamic slot in node['children'] as List<dynamic>)
              _track(slot as Map<String, dynamic>),
          ],
        );
      case 'FillRemaining':
        return SliverFillRemaining(
          key: key,
          hasScrollBody: node['hasScrollBody'] as bool,
          child: _box(node['extent'], _key()),
        );
      case 'FixedExtentList':
        return SliverFixedExtentList.builder(
          key: key,
          itemExtent: _number(node['extent']),
          itemCount: node['count'] as int,
          itemBuilder: (_, int index) => const SizedBox(),
        );
      case 'VariedExtentList':
        final List<dynamic> extents = node['extents'] as List<dynamic>;
        return SliverVariedExtentList.builder(
          key: key,
          itemExtentBuilder: (int index, _) =>
              index < extents.length ? _number(extents[index]) : null,
          itemCount: extents.length,
          itemBuilder: (_, int index) => const SizedBox(),
        );
      case 'List':
        return SliverList.list(
          key: key,
          children: <Widget>[
            for (final dynamic extent in node['extents'] as List<dynamic>) _box(extent),
          ],
        );
      case 'FillViewport':
        return SliverFillViewport(
          key: key,
          viewportFraction: _number(node['fraction']),
          padEnds: false,
          delegate: SliverChildBuilderDelegate(
            (_, int index) => const SizedBox(),
            childCount: node['count'] as int,
          ),
        );
      case 'Grid':
        return SliverGrid.builder(
          key: key,
          itemCount: node['count'] as int,
          itemBuilder: (_, int index) => const SizedBox(),
          gridDelegate: _grid(node),
        );
    }
    throw StateError('no sliver for a node of kind ${node['kind']}');
  }

  SliverGridDelegate _grid(Map<String, dynamic> node) {
    final int? count = node['crossAxisCount'] as int?;
    final double main = _number(node['mainAxisSpacing']);
    final double cross = _number(node['crossAxisSpacing']);
    final double ratio = _maybe(node['childAspectRatio']) ?? 1;
    final double? extent = _maybe(node['mainAxisExtent']);
    if (count != null) {
      return SliverGridDelegateWithFixedCrossAxisCount(
        crossAxisCount: count,
        mainAxisSpacing: main,
        crossAxisSpacing: cross,
        childAspectRatio: ratio,
        mainAxisExtent: extent,
      );
    }
    return SliverGridDelegateWithMaxCrossAxisExtent(
      maxCrossAxisExtent: _number(node['maxCrossAxisExtent']),
      mainAxisSpacing: main,
      crossAxisSpacing: cross,
      childAspectRatio: ratio,
      mainAxisExtent: extent,
    );
  }
}
