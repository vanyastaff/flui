// Lays out each case of ../../cases.json and writes ../../layout.json: Flutter's layout
// numbers, ADR-0406's independent source for layout geometry. See ../README.md.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

final String? _version = FlutterVersion.version;

void main() {
  final File cases = File('../cases.json');
  final Map<String, dynamic> corpus =
      jsonDecode(cases.readAsStringSync()) as Map<String, dynamic>;

  test('the run is on the Flutter the cases name', () {
    expect(_version, corpus['flutter'],
        reason: 'run the Flutter the cases name');
  });

  testWidgets('every case is laid out and written', (WidgetTester tester) async {
    expect(_version, corpus['flutter']);
    final List<dynamic> answered = <dynamic>[];
    for (final dynamic each in corpus['cases'] as List<dynamic>) {
      final Map<String, dynamic> case_ = each as Map<String, dynamic>;
      final List<GlobalKey> keys = <GlobalKey>[];
      final Widget tree = _node(case_['tree'] as Map<String, dynamic>, keys);
      final Map<String, dynamic> c = case_['constraints'] as Map<String, dynamic>;
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: OverflowBox(
            alignment: Alignment.topLeft,
            minWidth: _number(c['minWidth']),
            maxWidth: _bound(c['maxWidth']),
            minHeight: _number(c['minHeight']),
            maxHeight: _bound(c['maxHeight']),
            child: tree,
          ),
        ),
      );
      final Object? error = tester.takeException();
      expect(error, isNull, reason: '${case_['name']}: $error');
      final RenderBox root = keys.first.currentContext!.findRenderObject()! as RenderBox;
      final Offset origin = root.localToGlobal(Offset.zero);
      final List<List<double>> layout = keys.map((GlobalKey key) {
        final RenderBox box = key.currentContext!.findRenderObject()! as RenderBox;
        final Offset at = box.localToGlobal(Offset.zero) - origin;
        return <double>[at.dx, at.dy, box.size.width, box.size.height];
      }).toList();
      answered.add(<String, dynamic>{...case_, 'layout': layout});
      await tester.pumpWidget(const SizedBox());
    }
    final String text = const JsonEncoder.withIndent(' ').convert(<String, dynamic>{
      'flutter': corpus['flutter'],
      'cases': answered,
    });
    File('../layout.json').writeAsStringSync('$text\n');
  });
}

double _number(dynamic value) => (value as num).toDouble();

double _bound(dynamic value) => value == null ? double.infinity : _number(value);

double? _maybe(dynamic value) => value == null ? null : _number(value);

/// The widget of `node`, keyed so its render box is read back; its key is appended to `keys`
/// before its children's, the order the corpus lists the answers in.
Widget _node(Map<String, dynamic> node, List<GlobalKey> keys) {
  final GlobalKey key = GlobalKey();
  keys.add(key);
  Widget? child() {
    final dynamic c = node['child'];
    return c == null ? null : _node(c as Map<String, dynamic>, keys);
  }

  switch (node['kind'] as String) {
    case 'Line':
      return _Line(
          key: key,
          size: Size(_number(node['width']), _number(node['height'])),
          baseline: _maybe(node['baseline']));
    case 'Baseline':
      return Baseline(
          key: key,
          baseline: _number(node['baseline']),
          baselineType: TextBaseline.alphabetic,
          child: child());
    case 'SizedBox':
      return SizedBox(
          key: key, width: _maybe(node['width']), height: _maybe(node['height']), child: child());
    case 'ConstrainedBox':
      return ConstrainedBox(
        key: key,
        constraints: BoxConstraints(
          minWidth: _number(node['minWidth']),
          maxWidth: _bound(node['maxWidth']),
          minHeight: _number(node['minHeight']),
          maxHeight: _bound(node['maxHeight']),
        ),
        child: child(),
      );
    case 'Padding':
      return Padding(
        key: key,
        padding: EdgeInsets.fromLTRB(_number(node['left']), _number(node['top']),
            _number(node['right']), _number(node['bottom'])),
        child: child(),
      );
    case 'Align':
      return Align(
        key: key,
        alignment: Alignment(_number(node['x']), _number(node['y'])),
        widthFactor: _maybe(node['widthFactor']),
        heightFactor: _maybe(node['heightFactor']),
        child: child(),
      );
    case 'AspectRatio':
      return AspectRatio(key: key, aspectRatio: _number(node['ratio']), child: child());
    case 'IntrinsicWidth':
      return IntrinsicWidth(
        key: key,
        stepWidth: _maybe(node['stepWidth']),
        stepHeight: _maybe(node['stepHeight']),
        child: child(),
      );
    case 'IntrinsicHeight':
      return IntrinsicHeight(key: key, child: child());
    case 'Flex':
      return Flex(
        key: key,
        direction: node['direction'] == 'row' ? Axis.horizontal : Axis.vertical,
        mainAxisAlignment: MainAxisAlignment.values.byName(node['mainAxisAlignment'] as String),
        crossAxisAlignment:
            CrossAxisAlignment.values.byName(node['crossAxisAlignment'] as String),
        textBaseline: TextBaseline.alphabetic,
        mainAxisSize: MainAxisSize.values.byName(node['mainAxisSize'] as String),
        spacing: _number(node['spacing']),
        children: (node['children'] as List<dynamic>).map((dynamic each) {
          final Map<String, dynamic> slot = each as Map<String, dynamic>;
          final Widget inner = _node(slot['child'] as Map<String, dynamic>, keys);
          final dynamic flex = slot['flex'];
          if (flex == null) {
            return inner;
          }
          return Flexible(
            flex: flex as int,
            fit: slot['fit'] == 'tight' ? FlexFit.tight : FlexFit.loose,
            child: inner,
          );
        }).toList(),
      );
    case 'Table':
      final List<dynamic> tracks = node['tracks'] as List<dynamic>;
      final List<Widget> cells = (node['children'] as List<dynamic>).map((dynamic each) {
        final Map<String, dynamic> slot = each as Map<String, dynamic>;
        final Widget inner = _node(slot['child'] as Map<String, dynamic>, keys);
        final dynamic alignment = slot['alignment'];
        if (alignment == null) {
          return inner;
        }
        return TableCell(
          verticalAlignment: TableCellVerticalAlignment.values.byName(alignment as String),
          child: inner,
        );
      }).toList();
      return Table(
        key: key,
        textDirection: TextDirection.values.byName(node['textDirection'] as String),
        textBaseline: TextBaseline.alphabetic,
        defaultVerticalAlignment:
            TableCellVerticalAlignment.values.byName(node['alignment'] as String),
        columnWidths: <int, TableColumnWidth>{
          for (final (int x, dynamic track) in tracks.indexed)
            x: _track(track as Map<String, dynamic>),
        },
        children: <TableRow>[
          for (int first = 0; first < cells.length; first += tracks.length)
            TableRow(children: cells.sublist(first, first + tracks.length)),
        ],
      );
    case 'Stack':
      return Stack(
        key: key,
        alignment: Alignment(_number(node['alignmentX']), _number(node['alignmentY'])),
        fit: StackFit.values.byName(node['fit'] as String),
        children: (node['children'] as List<dynamic>).map((dynamic each) {
          final Map<String, dynamic> slot = each as Map<String, dynamic>;
          final Widget inner = _node(slot['child'] as Map<String, dynamic>, keys);
          const List<String> insets = <String>['left', 'top', 'right', 'bottom', 'width', 'height'];
          if (!insets.any(slot.containsKey)) {
            return inner;
          }
          return Positioned(
            left: _maybe(slot['left']),
            top: _maybe(slot['top']),
            right: _maybe(slot['right']),
            bottom: _maybe(slot['bottom']),
            width: _maybe(slot['width']),
            height: _maybe(slot['height']),
            child: inner,
          );
        }).toList(),
      );
    case 'Wrap':
      return Wrap(
        key: key,
        direction: node['direction'] == 'horizontal' ? Axis.horizontal : Axis.vertical,
        spacing: _number(node['spacing']),
        runSpacing: _number(node['runSpacing']),
        alignment: WrapAlignment.values.byName(node['alignment'] as String),
        runAlignment: WrapAlignment.values.byName(node['runAlignment'] as String),
        crossAxisAlignment:
            WrapCrossAlignment.values.byName(node['crossAxisAlignment'] as String),
        children: (node['children'] as List<dynamic>)
            .map((dynamic each) => _node(each as Map<String, dynamic>, keys))
            .toList(),
      );
  }
  throw ArgumentError('no widget for ${node['kind']}');
}

/// The width of a table's column: one entry named for its kind.
TableColumnWidth _track(Map<String, dynamic> width) {
  final MapEntry<String, dynamic>(:String key, :dynamic value) = width.entries.single;
  TableColumnWidth of(int index) =>
      _track((value as List<dynamic>)[index] as Map<String, dynamic>);
  return switch (key) {
    'fixed' => FixedColumnWidth(_number(value)),
    'flex' => FlexColumnWidth(_number(value)),
    'fraction' => FractionColumnWidth(_number(value)),
    'intrinsic' => IntrinsicColumnWidth(flex: _maybe(value)),
    'max' => MaxColumnWidth(of(0), of(1)),
    'min' => MinColumnWidth(of(0), of(1)),
    _ => throw ArgumentError('no column width $key'),
  };
}

/// A box of a size and a baseline of its own, as a line of text is without a font to measure.
class _Line extends LeafRenderObjectWidget {
  const _Line({super.key, required this.size, this.baseline});

  final Size size;
  final double? baseline;

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderLine(size, baseline);
}

class _RenderLine extends RenderBox {
  _RenderLine(this.wanted, this.baseline);

  final Size wanted;
  final double? baseline;

  @override
  double computeMinIntrinsicWidth(double height) => wanted.width;

  @override
  double computeMaxIntrinsicWidth(double height) => wanted.width;

  @override
  double computeMinIntrinsicHeight(double width) => wanted.height;

  @override
  double computeMaxIntrinsicHeight(double width) => wanted.height;

  @override
  Size computeDryLayout(BoxConstraints constraints) => constraints.constrain(wanted);

  @override
  double? computeDryBaseline(BoxConstraints constraints, TextBaseline type) => baseline;

  @override
  double? computeDistanceToActualBaseline(TextBaseline type) => baseline;

  @override
  void performLayout() {
    size = constraints.constrain(wanted);
  }
}
