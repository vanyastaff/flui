// The widgets the corpora are written in: one for each kind a case names. See ../README.md.

import 'dart:math' as math;

import 'package:flutter/widgets.dart';

double number(dynamic value) => (value as num).toDouble();

double bound(dynamic value) => value == null ? double.infinity : number(value);

double? maybe(dynamic value) => value == null ? null : number(value);

/// The widget of `node`, keyed so its render box is read back; its key is appended to `keys`
/// before its children's, the order the corpus lists the answers in.
Widget boxOf(Map<String, dynamic> node, List<GlobalKey> keys) {
  final GlobalKey key = GlobalKey();
  keys.add(key);
  Widget? child() {
    final dynamic c = node['child'];
    return c == null ? null : boxOf(c as Map<String, dynamic>, keys);
  }

  switch (node['kind'] as String) {
    case 'Line':
      return _Line(
          key: key,
          size: Size(number(node['width']), number(node['height'])),
          baseline: maybe(node['baseline']));
    case 'Baseline':
      return Baseline(
          key: key,
          baseline: number(node['baseline']),
          baselineType: TextBaseline.alphabetic,
          child: child());
    case 'SizedBox':
      return SizedBox(
          key: key, width: maybe(node['width']), height: maybe(node['height']), child: child());
    case 'ConstrainedBox':
      return ConstrainedBox(
        key: key,
        constraints: BoxConstraints(
          minWidth: number(node['minWidth']),
          maxWidth: bound(node['maxWidth']),
          minHeight: number(node['minHeight']),
          maxHeight: bound(node['maxHeight']),
        ),
        child: child(),
      );
    case 'Padding':
      return Padding(
        key: key,
        padding: EdgeInsets.fromLTRB(number(node['left']), number(node['top']),
            number(node['right']), number(node['bottom'])),
        child: child(),
      );
    case 'Align':
      return Align(
        key: key,
        alignment: Alignment(number(node['x']), number(node['y'])),
        widthFactor: maybe(node['widthFactor']),
        heightFactor: maybe(node['heightFactor']),
        child: child(),
      );
    case 'AspectRatio':
      return AspectRatio(key: key, aspectRatio: number(node['ratio']), child: child());
    case 'IntrinsicWidth':
      return IntrinsicWidth(
        key: key,
        stepWidth: maybe(node['stepWidth']),
        stepHeight: maybe(node['stepHeight']),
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
        spacing: number(node['spacing']),
        children: (node['children'] as List<dynamic>).map((dynamic each) {
          final Map<String, dynamic> slot = each as Map<String, dynamic>;
          final Widget inner = boxOf(slot['child'] as Map<String, dynamic>, keys);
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
        final Widget inner = boxOf(slot['child'] as Map<String, dynamic>, keys);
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
        alignment: Alignment(number(node['alignmentX']), number(node['alignmentY'])),
        fit: StackFit.values.byName(node['fit'] as String),
        children: (node['children'] as List<dynamic>).map((dynamic each) {
          final Map<String, dynamic> slot = each as Map<String, dynamic>;
          final Widget inner = boxOf(slot['child'] as Map<String, dynamic>, keys);
          const List<String> insets = <String>['left', 'top', 'right', 'bottom', 'width', 'height'];
          if (!insets.any(slot.containsKey)) {
            return inner;
          }
          return Positioned(
            left: maybe(slot['left']),
            top: maybe(slot['top']),
            right: maybe(slot['right']),
            bottom: maybe(slot['bottom']),
            width: maybe(slot['width']),
            height: maybe(slot['height']),
            child: inner,
          );
        }).toList(),
      );
    case 'Wrap':
      return Wrap(
        key: key,
        direction: node['direction'] == 'horizontal' ? Axis.horizontal : Axis.vertical,
        spacing: number(node['spacing']),
        runSpacing: number(node['runSpacing']),
        alignment: WrapAlignment.values.byName(node['alignment'] as String),
        runAlignment: WrapAlignment.values.byName(node['runAlignment'] as String),
        crossAxisAlignment:
            WrapCrossAlignment.values.byName(node['crossAxisAlignment'] as String),
        children: (node['children'] as List<dynamic>)
            .map((dynamic each) => boxOf(each as Map<String, dynamic>, keys))
            .toList(),
      );
    case 'Listener':
      return Listener(key: key, behavior: _behavior(node), child: child());
    case 'MouseRegion':
      return MouseRegion(
        key: key,
        opaque: node['opaque'] as bool,
        hitTestBehavior: _behavior(node),
        child: child(),
      );
    case 'IgnorePointer':
      return IgnorePointer(key: key, ignoring: node['on'] as bool, child: child());
    case 'AbsorbPointer':
      return AbsorbPointer(key: key, absorbing: node['on'] as bool, child: child());
    case 'Offstage':
      return Offstage(key: key, offstage: node['on'] as bool, child: child());
    case 'Opacity':
      return Opacity(key: key, opacity: number(node['opacity']), child: child());
    case 'DecoratedBox':
      return DecoratedBox(
        key: key,
        decoration: node['circle'] == true
            ? const BoxDecoration(color: Color(0xFF336699), shape: BoxShape.circle)
            : BoxDecoration(
                color: const Color(0xFF336699),
                borderRadius: BorderRadius.circular(number(node['radius']))),
        child: child(),
      );
    case 'PhysicalModel':
      return PhysicalModel(
        key: key,
        color: const Color(0xFF336699),
        shape: node['circle'] == true ? BoxShape.circle : BoxShape.rectangle,
        borderRadius:
            node['circle'] == true ? null : BorderRadius.circular(number(node['radius'])),
        clipBehavior: _clip(node),
        child: child(),
      );
    case 'ClipRect':
      return ClipRect(key: key, clipBehavior: _clip(node), child: child());
    case 'ClipOval':
      return ClipOval(key: key, clipBehavior: _clip(node), child: child());
    case 'ClipRRect':
      return ClipRRect(
        key: key,
        borderRadius: BorderRadius.circular(number(node['radius'])),
        clipBehavior: _clip(node),
        child: child(),
      );
    case 'Transform':
      final dynamic x = node['alignmentX'];
      final dynamic originX = node['originX'];
      return Transform(
        key: key,
        transform: Matrix4.translationValues(number(node['dx']), number(node['dy']), 0)
          ..rotateZ(number(node['degrees']) * math.pi / 180)
          ..scaleByDouble(number(node['scaleX']), number(node['scaleY']), 1, 1),
        alignment: x == null ? null : Alignment(number(x), number(node['alignmentY'])),
        origin: originX == null ? null : Offset(number(originX), number(node['originY'])),
        transformHitTests: node['hits'] as bool,
        child: child(),
      );
    case 'FractionalTranslation':
      return FractionalTranslation(
        key: key,
        translation: Offset(number(node['dx']), number(node['dy'])),
        transformHitTests: node['hits'] as bool,
        child: child(),
      );
    case 'RotatedBox':
      return RotatedBox(key: key, quarterTurns: node['quarterTurns'] as int, child: child());
    case 'FittedBox':
      return FittedBox(
        key: key,
        fit: BoxFit.values.byName(node['fit'] as String),
        alignment: Alignment(number(node['x']), number(node['y'])),
        clipBehavior: _clip(node),
        child: child(),
      );
    case 'OverflowBox':
      return OverflowBox(
        key: key,
        alignment: Alignment(number(node['x']), number(node['y'])),
        minWidth: maybe(node['minWidth']),
        maxWidth: maybe(node['maxWidth']),
        minHeight: maybe(node['minHeight']),
        maxHeight: maybe(node['maxHeight']),
        child: child(),
      );
    case 'SizedOverflowBox':
      return SizedOverflowBox(
        key: key,
        alignment: Alignment(number(node['x']), number(node['y'])),
        size: Size(number(node['width']), number(node['height'])),
        child: child(),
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
    'fixed' => FixedColumnWidth(number(value)),
    'flex' => FlexColumnWidth(number(value)),
    'fraction' => FractionColumnWidth(number(value)),
    'intrinsic' => IntrinsicColumnWidth(flex: maybe(value)),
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
  bool hitTestSelf(Offset position) => true;

  @override
  void performLayout() {
    size = constraints.constrain(wanted);
  }
}

HitTestBehavior _behavior(Map<String, dynamic> node) =>
    HitTestBehavior.values.byName(node['behavior'] as String);

/// A clip that cuts, or none where the node says `"cuts": false`.
Clip _clip(Map<String, dynamic> node) => node['cuts'] as bool ? Clip.hardEdge : Clip.none;
