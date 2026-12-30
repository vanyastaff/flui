// Lays out each case of ../../cases.json and writes ../../layout.json: Flutter's layout
// numbers, ADR-0406's independent source for layout geometry. See ../README.md.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'boxes.dart';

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
      final Widget tree = boxOf(case_['tree'] as Map<String, dynamic>, keys);
      final Map<String, dynamic> c = case_['constraints'] as Map<String, dynamic>;
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: OverflowBox(
            alignment: Alignment.topLeft,
            minWidth: number(c['minWidth']),
            maxWidth: bound(c['maxWidth']),
            minHeight: number(c['minHeight']),
            maxHeight: bound(c['maxHeight']),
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
