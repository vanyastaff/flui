// Lays out each case of ../../texts.json and writes ../../text_lines.json. See ../README.md.

import 'dart:convert';
import 'dart:io';
import 'dart:ui' show LineMetrics;

import 'package:flutter/painting.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// The face both frameworks set the texts in.
const String _face = '../../../../assets/fonts/Roboto-Regular.ttf';

void main() {
  test('every text of the corpus is laid out', () async {
    final FontLoader loader = FontLoader('Roboto')
      ..addFont(Future<ByteData>.value(ByteData.sublistView(File(_face).readAsBytesSync())));
    await loader.load();
    final Map<String, dynamic> corpus =
        jsonDecode(File('../texts.json').readAsStringSync()) as Map<String, dynamic>;
    expect(FlutterVersion.version, corpus['flutter'], reason: 'run the Flutter the cases name');
    final List<String> written = <String>[
      for (final dynamic case_ in corpus['cases'] as List<dynamic>)
        _answer(case_ as Map<String, dynamic>),
    ];
    File('../text_lines.json').writeAsStringSync(
        '{\n"flutter": "${FlutterVersion.version}",\n"cases": [\n${written.join(',\n')}\n]\n}\n');
  });
}

String _answer(Map<String, dynamic> case_) {
  final double width = (case_['width'] as num).toDouble();
  final TextPainter painter = TextPainter(
    text: TextSpan(
      text: case_['text'] as String,
      style: TextStyle(fontFamily: 'Roboto', fontSize: (case_['size'] as num).toDouble()),
    ),
    textAlign: TextAlign.values.byName(case_['align'] as String),
    textDirection: TextDirection.ltr,
    maxLines: case_['maxLines'] as int?,
  )..layout(minWidth: width, maxWidth: width);
  final List<LineMetrics> lines = painter.computeLineMetrics();
  final String text = painter.plainText;

  /// The line that holds `y`.
  int lineAt(double y) {
    final int line = lines.indexWhere((LineMetrics line) => y < line.baseline);
    return line < 0 ? lines.length - 1 : line;
  }

  final String answer = <String>[
    '"cut": ${painter.didExceedMaxLines}',
    '"widest": ${painter.maxIntrinsicWidth}',
    '"lines": ${jsonEncode(<dynamic>[
          for (final LineMetrics line in lines) <dynamic>[line.left, line.width, line.hardBreak],
        ])}',
    '"carets": ${jsonEncode(<dynamic>[
          for (int offset = 0; offset <= text.length; offset++)
            if (painter.getOffsetForCaret(TextPosition(offset: offset), Rect.zero)
                case final Offset caret)
              <dynamic>[lineAt(caret.dy), caret.dx],
        ])}',
    '"points": ${jsonEncode(<dynamic>[
          for (int line = 0; line < lines.length; line++)
            for (double x = 3.25; x < width; x += width / 7)
              if (painter.getPositionForOffset(Offset(x, lines[line].baseline - 3))
                  case final TextPosition at)
                <dynamic>[line, x, at.offset],
        ])}',
  ].join(',\n  ');
  painter.dispose();
  return ' {"name": ${jsonEncode(case_['name'])},\n  $answer}';
}
