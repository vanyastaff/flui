// What Flutter hits at a point of a case, read back as numbers.

import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

/// The path of a hit at `point` of the box of `keys.first`: for each box on it, the innermost
/// first, its place in `keys` and the point as that box sees it.
List<List<double>> hitsOf(List<GlobalKey> keys, Offset point) {
  RenderBox boxOf(GlobalKey key) => key.currentContext!.findRenderObject()! as RenderBox;
  final Map<HitTestTarget, int> places = Map<HitTestTarget, int>.identity();
  for (final (int place, GlobalKey key) in keys.indexed) {
    places[boxOf(key)] = place;
  }
  final BoxHitTestResult result = BoxHitTestResult();
  boxOf(keys.first).hitTest(result, position: point);
  return result.path.map((HitTestEntry entry) {
    final Offset seen = MatrixUtils.transformPoint(entry.transform!, point);
    return <double>[places[entry.target]!.toDouble(), seen.dx, seen.dy];
  }).toList();
}

/// What a hit at `point` of `viewport` finds of the boxes its slivers hold: the place in `keys` of
/// the box or of the sliver it is an item of, the item's index or -1, and the point as the box sees
/// it. Null where Flutter hits a box elsewhere than it paints it.
List<List<double>>? boxHitsOf(RenderBox viewport, List<GlobalKey> keys, Offset point) {
  final Map<HitTestTarget, List<double>> places = Map<HitTestTarget, List<double>>.identity();
  for (final (int place, GlobalKey key) in keys.indexed) {
    RenderObject node = key.currentContext!.findRenderObject()!;
    if (node is RenderSliverEdgeInsetsPadding && node.child is RenderSliverFillViewport) {
      node = node.child!;
    }
    if (node is RenderBox) {
      places[node] = <double>[place.toDouble(), -1];
    } else if (node is RenderSliverMultiBoxAdaptor) {
      for (RenderBox? item = node.firstChild; item != null; item = node.childAfter(item)) {
        places[item] = <double>[place.toDouble(), node.indexOf(item).toDouble()];
      }
    }
  }
  final BoxHitTestResult result = BoxHitTestResult();
  viewport.hitTest(result, position: point);
  final List<List<double>> hits = <List<double>>[];
  for (final HitTestEntry entry in result.path) {
    final List<double>? place = places[entry.target];
    if (place == null) {
      continue;
    }
    final RenderBox box = entry.target as RenderBox;
    final Offset seen = MatrixUtils.transformPoint(entry.transform!, point);
    final Offset painted = MatrixUtils.transformPoint(box.getTransformTo(viewport), Offset.zero);
    if ((point - painted - seen).distance > 1e-6) {
      return null;
    }
    hits.add(<double>[...place, seen.dx, seen.dy]);
  }
  return hits;
}
