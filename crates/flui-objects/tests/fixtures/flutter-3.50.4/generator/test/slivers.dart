// The viewports the corpora are written in: one sliver for each kind a case names. See
// ../README.md.

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

import 'boxes.dart';

/// The size of every case's viewport.
const Size screen = Size(300, 200);

/// Builds the widgets of a case, a key for each node: a sliver before what it holds, the order
/// the answers are listed in.
class SliverCase {
  bool horizontal = false;
  final List<GlobalKey> keys = <GlobalKey>[];

  GlobalKey _key() {
    final GlobalKey key = GlobalKey();
    keys.add(key);
    return key;
  }

  /// The viewport of `case_`.
  Widget viewport(Map<String, dynamic> case_, GlobalKey key) {
    final AxisDirection direction = AxisDirection.values.byName(case_['direction'] as String);
    horizontal = axisDirectionToAxis(direction) == Axis.horizontal;
    final List<Widget> slivers = _all(case_['slivers']);
    final int? center = case_['center'] as int?;
    return Directionality(
      textDirection: TextDirection.ltr,
      child: Align(
        alignment: Alignment.topLeft,
        child: SizedBox.fromSize(
          size: screen,
          child: Viewport(
            key: key,
            axisDirection: direction,
            crossAxisDirection: horizontal ? AxisDirection.down : AxisDirection.right,
            offset: ViewportOffset.fixed(number(case_['offset'])),
            center: center == null ? null : slivers[center].key,
            slivers: slivers,
          ),
        ),
      ),
    );
  }

  /// A box as long as `extent`, or as it is let, that takes every point.
  Widget _box(dynamic extent, [Key? key]) => Listener(
    key: key,
    behavior: HitTestBehavior.opaque,
    child: horizontal
        ? SizedBox(width: maybe(extent))
        : SizedBox(height: maybe(extent)),
  );

  List<Widget> _all(dynamic nodes) => <Widget>[
    for (final dynamic node in nodes as List<dynamic>) _sliver(node as Map<String, dynamic>),
  ];

  Widget _track(Map<String, dynamic> slot) {
    final double? most = maybe(slot['maxExtent']);
    final Map<String, dynamic> child = slot['child'] as Map<String, dynamic>;
    if (most != null) {
      return SliverConstrainedCrossAxis(key: _key(), maxExtent: most, sliver: _sliver(child));
    }
    return SliverCrossAxisExpanded(flex: (slot['flex'] ?? 1) as int, sliver: _sliver(child));
  }

  Widget _sliver(Map<String, dynamic> node) {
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
            number(node['left']),
            number(node['top']),
            number(node['right']),
            number(node['bottom']),
          ),
          sliver: _sliver(node['child'] as Map<String, dynamic>),
        );
      case 'MainAxisGroup':
        return SliverMainAxisGroup(key: key, slivers: _all(node['children']));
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
          itemExtent: number(node['extent']),
          itemCount: node['count'] as int,
          itemBuilder: (_, int index) => _box(null),
        );
      case 'VariedExtentList':
        final List<dynamic> extents = node['extents'] as List<dynamic>;
        return SliverVariedExtentList.builder(
          key: key,
          itemExtentBuilder: (int index, _) =>
              index < extents.length ? number(extents[index]) : null,
          itemCount: extents.length,
          itemBuilder: (_, int index) => _box(null),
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
          viewportFraction: number(node['fraction']),
          padEnds: false,
          delegate: SliverChildBuilderDelegate(
            (_, int index) => _box(null),
            childCount: node['count'] as int,
          ),
        );
      case 'Grid':
        return SliverGrid.builder(
          key: key,
          itemCount: node['count'] as int,
          itemBuilder: (_, int index) => _box(null),
          gridDelegate: _grid(node),
        );
    }
    throw StateError('no sliver for a node of kind ${node['kind']}');
  }

  SliverGridDelegate _grid(Map<String, dynamic> node) {
    final int? count = node['crossAxisCount'] as int?;
    final double main = number(node['mainAxisSpacing']);
    final double cross = number(node['crossAxisSpacing']);
    final double ratio = maybe(node['childAspectRatio']) ?? 1;
    final double? extent = maybe(node['mainAxisExtent']);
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
      maxCrossAxisExtent: number(node['maxCrossAxisExtent']),
      mainAxisSpacing: main,
      crossAxisSpacing: cross,
      childAspectRatio: ratio,
      mainAxisExtent: extent,
    );
  }
}
