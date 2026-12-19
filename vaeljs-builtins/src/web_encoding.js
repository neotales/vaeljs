    function createTextEncoding(encodeUtf8, decodeUtf8, maxDecodeBytes) {
        class TextEncoder {
            get encoding() { return "utf-8"; }

            encode(input = "") {
                return encodeUtf8(stringCoerce(input));
            }

            encodeInto(source, destination) {
                const str = stringCoerce(source);
                if (taTagOf(destination) !== "Uint8Array") {
                    throw new makeTypeError("destination must be a Uint8Array");
                }
                const view = readViewSlice(destination);
                const capacity = taByteLengthOf(view);
                let read = 0;
                let written = 0;
                while (read < str.length) {
                    let cp = stringCodePointAt(str, read);
                    const charLen = cp > 0xffff ? 2 : 1;
                    if (cp >= 0xd800 && cp <= 0xdfff) cp = 0xfffd;
                    const byteNeed = cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
                    if (written + byteNeed > capacity) break;
                    if (byteNeed === 1) view[written++] = cp;
                    else {
                        const prefix = byteNeed === 2 ? 0xc0 : byteNeed === 3 ? 0xe0 : 0xf0;
                        view[written++] = prefix | (cp >> (6 * (byteNeed - 1)));
                        for (let shift = 6 * (byteNeed - 2); shift >= 0; shift -= 6) {
                            view[written++] = 0x80 | ((cp >> shift) & 0x3f);
                        }
                    }
                    read += charLen;
                }
                return { read, written };
            }
        }

        // WHATWG label set for every encoding this decoder implements.
        // Multi-byte encodings (Shift_JIS, GBK, Big5, EUC-KR, ISO-2022-JP,
        // EUC-JP, UTF-7, replacement) are not implemented and keep throwing
        // ERR_ENCODING_NOT_SUPPORTED; `node:sea`'s types document this set.
        function normalizeLabel(label) {
            switch (stringToLowerCase(stringTrim(label))) {
                case "utf-8":
                case "utf8":
                case "unicode-1-1-utf-8":
                case "unicode11utf8":
                case "unicode20utf8":
                case "x-unicode20utf8":
                    return "utf-8";
                case "utf-16le":
                case "utf-16":
                case "ucs-2":
                case "csunicode":
                case "iso-10646-ucs-2":
                case "unicode":
                case "unicodefeff":
                    return "utf-16le";
                case "utf-16be":
                case "unicodefffe":
                    return "utf-16be";
                case "windows-1252":
                case "cp1252":
                case "x-cp1252":
                case "latin1":
                case "iso-8859-1":
                case "iso8859-1":
                case "iso88591":
                case "iso_8859-1":
                case "iso_8859-1:1987":
                case "ascii":
                case "us-ascii":
                case "ansi_x3.4-1968":
                case "cp819":
                case "ibm819":
                case "iso-ir-100":
                case "csisolatin1":
                case "l1":
                    return "windows-1252";
                case "iso-8859-2":
                case "latin2":
                case "iso8859-2":
                case "iso88592":
                case "csisolatin2":
                case "l2":
                case "iso-ir-101":
                    return "iso-8859-2";
                case "iso-8859-3":
                case "latin3":
                case "iso8859-3":
                case "iso88593":
                case "csisolatin3":
                case "l3":
                case "iso-ir-109":
                    return "iso-8859-3";
                case "iso-8859-4":
                case "latin4":
                case "iso8859-4":
                case "iso88594":
                case "csisolatin4":
                case "l4":
                case "iso-ir-110":
                    return "iso-8859-4";
                case "iso-8859-5":
                case "cyrillic":
                case "iso8859-5":
                case "iso88595":
                case "csisolatincyrillic":
                case "iso-ir-144":
                    return "iso-8859-5";
                case "iso-8859-6":
                case "arabic":
                case "iso8859-6":
                case "iso88596":
                case "csisolatinarabic":
                case "csiso88596e":
                case "ecma-114":
                case "iso-ir-127":
                    return "iso-8859-6";
                case "iso-8859-7":
                case "greek":
                case "iso8859-7":
                case "iso88597":
                case "csisolatingreek":
                case "ecma-118":
                case "elot_928":
                case "iso-ir-126":
                    return "iso-8859-7";
                case "iso-8859-8":
                case "hebrew":
                case "iso8859-8":
                case "iso88598":
                case "csiso88598e":
                case "iso-ir-138":
                    return "iso-8859-8";
                case "iso-8859-8-i":
                case "csiso88598i":
                    return "iso-8859-8-i";
                case "iso-8859-10":
                case "latin6":
                case "iso8859-10":
                case "iso885910":
                case "csisolatin6":
                case "iso-ir-157":
                    return "iso-8859-10";
                case "iso-8859-13":
                case "iso8859-13":
                case "iso885913":
                    return "iso-8859-13";
                case "iso-8859-14":
                case "iso8859-14":
                case "iso885914":
                    return "iso-8859-14";
                case "iso-8859-15":
                case "iso8859-15":
                case "iso885915":
                case "csisolatin9":
                case "l9":
                    return "iso-8859-15";
                case "iso-8859-16":
                    return "iso-8859-16";
                case "windows-874":
                case "dos-874":
                case "iso-8859-11":
                case "iso885911":
                case "tis-620":
                    return "windows-874";
                case "windows-1250":
                case "cp1250":
                case "x-cp1250":
                    return "windows-1250";
                case "windows-1251":
                case "cp1251":
                case "x-cp1251":
                    return "windows-1251";
                case "windows-1253":
                case "cp1253":
                case "x-cp1253":
                    return "windows-1253";
                case "windows-1254":
                case "cp1254":
                case "x-cp1254":
                case "csisolatin5":
                case "iso-8859-9":
                case "iso88599":
                case "latin5":
                    return "windows-1254";
                case "windows-1255":
                case "cp1255":
                case "x-cp1255":
                    return "windows-1255";
                case "windows-1256":
                case "cp1256":
                case "x-cp1256":
                    return "windows-1256";
                case "windows-1257":
                case "cp1257":
                case "x-cp1257":
                    return "windows-1257";
                case "windows-1258":
                case "cp1258":
                case "x-cp1258":
                    return "windows-1258";
                case "koi8-r":
                case "koi8_r":
                case "cskoi8r":
                case "koi8":
                    return "koi8-r";
                case "koi8-u":
                case "koi8-ru":
                    return "koi8-u";
                case "macintosh":
                case "mac":
                case "csmacintosh":
                    return "macintosh";
                case "x-user-defined":
                    return "x-user-defined";
                default:
                    throw encodingError(makeRangeError, "ERR_ENCODING_NOT_SUPPORTED", `The "${label}" encoding is not supported`);
            }
        }

        // Only a valid but incomplete UTF-8 sequence can be deferred. Invalid
        // continuations must be reported in the chunk in which they arrive.
        function utf8End(bytes, length) {
            let i = length - 1;
            while (i > 0 && length - i < 4 && (bytes[i] & 0xc0) === 0x80) i--;
            const lead = bytes[i];
            const count = lead >= 0xc2 && lead <= 0xdf ? 2 :
                lead >= 0xe0 && lead <= 0xef ? 3 : lead >= 0xf0 && lead <= 0xf4 ? 4 : 1;
            if (length - i >= count) return length;
            const first = bytes[i + 1];
            if ((lead === 0xe0 && first < 0xa0) || (lead === 0xed && first > 0x9f) ||
                (lead === 0xf0 && first < 0x90) || (lead === 0xf4 && first > 0x8f)) return length;
            return i;
        }

        // WHATWG single-byte tables for bytes 0x80-0xFF (Encoding Standard indexes).
        // Null-prototype so `Object.prototype["utf-8"]` style pollution can
        // never masquerade as a table entry (R2, Sec M1).
        const singleByteTables = {
            __proto__: null,
            "windows-1252": "\u20ac\u0081\u201a\u0192\u201e\u2026\u2020\u2021\u02c6\u2030\u0160\u2039\u0152\u008d\u017d\u008f\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u02dc\u2122\u0161\u203a\u0153\u009d\u017e\u0178\u00a0\u00a1\u00a2\u00a3\u00a4\u00a5\u00a6\u00a7\u00a8\u00a9\u00aa\u00ab\u00ac\u00ad\u00ae\u00af\u00b0\u00b1\u00b2\u00b3\u00b4\u00b5\u00b6\u00b7\u00b8\u00b9\u00ba\u00bb\u00bc\u00bd\u00be\u00bf\u00c0\u00c1\u00c2\u00c3\u00c4\u00c5\u00c6\u00c7\u00c8\u00c9\u00ca\u00cb\u00cc\u00cd\u00ce\u00cf\u00d0\u00d1\u00d2\u00d3\u00d4\u00d5\u00d6\u00d7\u00d8\u00d9\u00da\u00db\u00dc\u00dd\u00de\u00df\u00e0\u00e1\u00e2\u00e3\u00e4\u00e5\u00e6\u00e7\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ee\u00ef\u00f0\u00f1\u00f2\u00f3\u00f4\u00f5\u00f6\u00f7\u00f8\u00f9\u00fa\u00fb\u00fc\u00fd\u00fe\u00ff",
            "iso-8859-2": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u0104\u02d8\u0141\u00a4\u013d\u015a\u00a7\u00a8\u0160\u015e\u0164\u0179\u00ad\u017d\u017b\u00b0\u0105\u02db\u0142\u00b4\u013e\u015b\u02c7\u00b8\u0161\u015f\u0165\u017a\u02dd\u017e\u017c\u0154\u00c1\u00c2\u0102\u00c4\u0139\u0106\u00c7\u010c\u00c9\u0118\u00cb\u011a\u00cd\u00ce\u010e\u0110\u0143\u0147\u00d3\u00d4\u0150\u00d6\u00d7\u0158\u016e\u00da\u0170\u00dc\u00dd\u0162\u00df\u0155\u00e1\u00e2\u0103\u00e4\u013a\u0107\u00e7\u010d\u00e9\u0119\u00eb\u011b\u00ed\u00ee\u010f\u0111\u0144\u0148\u00f3\u00f4\u0151\u00f6\u00f7\u0159\u016f\u00fa\u0171\u00fc\u00fd\u0163\u02d9",
            "iso-8859-3": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u0126\u02d8\u00a3\u00a4\ufffd\u0124\u00a7\u00a8\u0130\u015e\u011e\u0134\u00ad\ufffd\u017b\u00b0\u0127\u00b2\u00b3\u00b4\u00b5\u0125\u00b7\u00b8\u0131\u015f\u011f\u0135\u00bd\ufffd\u017c\u00c0\u00c1\u00c2\ufffd\u00c4\u010a\u0108\u00c7\u00c8\u00c9\u00ca\u00cb\u00cc\u00cd\u00ce\u00cf\ufffd\u00d1\u00d2\u00d3\u00d4\u0120\u00d6\u00d7\u011c\u00d9\u00da\u00db\u00dc\u016c\u015c\u00df\u00e0\u00e1\u00e2\ufffd\u00e4\u010b\u0109\u00e7\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ee\u00ef\ufffd\u00f1\u00f2\u00f3\u00f4\u0121\u00f6\u00f7\u011d\u00f9\u00fa\u00fb\u00fc\u016d\u015d\u02d9",
            "iso-8859-4": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u0104\u0138\u0156\u00a4\u0128\u013b\u00a7\u00a8\u0160\u0112\u0122\u0166\u00ad\u017d\u00af\u00b0\u0105\u02db\u0157\u00b4\u0129\u013c\u02c7\u00b8\u0161\u0113\u0123\u0167\u014a\u017e\u014b\u0100\u00c1\u00c2\u00c3\u00c4\u00c5\u00c6\u012e\u010c\u00c9\u0118\u00cb\u0116\u00cd\u00ce\u012a\u0110\u0145\u014c\u0136\u00d4\u00d5\u00d6\u00d7\u00d8\u0172\u00da\u00db\u00dc\u0168\u016a\u00df\u0101\u00e1\u00e2\u00e3\u00e4\u00e5\u00e6\u012f\u010d\u00e9\u0119\u00eb\u0117\u00ed\u00ee\u012b\u0111\u0146\u014d\u0137\u00f4\u00f5\u00f6\u00f7\u00f8\u0173\u00fa\u00fb\u00fc\u0169\u016b\u02d9",
            "iso-8859-5": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u0401\u0402\u0403\u0404\u0405\u0406\u0407\u0408\u0409\u040a\u040b\u040c\u00ad\u040e\u040f\u0410\u0411\u0412\u0413\u0414\u0415\u0416\u0417\u0418\u0419\u041a\u041b\u041c\u041d\u041e\u041f\u0420\u0421\u0422\u0423\u0424\u0425\u0426\u0427\u0428\u0429\u042a\u042b\u042c\u042d\u042e\u042f\u0430\u0431\u0432\u0433\u0434\u0435\u0436\u0437\u0438\u0439\u043a\u043b\u043c\u043d\u043e\u043f\u0440\u0441\u0442\u0443\u0444\u0445\u0446\u0447\u0448\u0449\u044a\u044b\u044c\u044d\u044e\u044f\u2116\u0451\u0452\u0453\u0454\u0455\u0456\u0457\u0458\u0459\u045a\u045b\u045c\u00a7\u045e\u045f",
            "iso-8859-6": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\ufffd\ufffd\ufffd\u00a4\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\u060c\u00ad\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\u061b\ufffd\ufffd\ufffd\u061f\ufffd\u0621\u0622\u0623\u0624\u0625\u0626\u0627\u0628\u0629\u062a\u062b\u062c\u062d\u062e\u062f\u0630\u0631\u0632\u0633\u0634\u0635\u0636\u0637\u0638\u0639\u063a\ufffd\ufffd\ufffd\ufffd\ufffd\u0640\u0641\u0642\u0643\u0644\u0645\u0646\u0647\u0648\u0649\u064a\u064b\u064c\u064d\u064e\u064f\u0650\u0651\u0652\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd",
            "iso-8859-7": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u2018\u2019\u00a3\u20ac\u20af\u00a6\u00a7\u00a8\u00a9\u037a\u00ab\u00ac\u00ad\ufffd\u2015\u00b0\u00b1\u00b2\u00b3\u0384\u0385\u0386\u00b7\u0388\u0389\u038a\u00bb\u038c\u00bd\u038e\u038f\u0390\u0391\u0392\u0393\u0394\u0395\u0396\u0397\u0398\u0399\u039a\u039b\u039c\u039d\u039e\u039f\u03a0\u03a1\ufffd\u03a3\u03a4\u03a5\u03a6\u03a7\u03a8\u03a9\u03aa\u03ab\u03ac\u03ad\u03ae\u03af\u03b0\u03b1\u03b2\u03b3\u03b4\u03b5\u03b6\u03b7\u03b8\u03b9\u03ba\u03bb\u03bc\u03bd\u03be\u03bf\u03c0\u03c1\u03c2\u03c3\u03c4\u03c5\u03c6\u03c7\u03c8\u03c9\u03ca\u03cb\u03cc\u03cd\u03ce\ufffd",
            "iso-8859-8": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\ufffd\u00a2\u00a3\u00a4\u00a5\u00a6\u00a7\u00a8\u00a9\u00d7\u00ab\u00ac\u00ad\u00ae\u00af\u00b0\u00b1\u00b2\u00b3\u00b4\u00b5\u00b6\u00b7\u00b8\u00b9\u00f7\u00bb\u00bc\u00bd\u00be\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\u2017\u05d0\u05d1\u05d2\u05d3\u05d4\u05d5\u05d6\u05d7\u05d8\u05d9\u05da\u05db\u05dc\u05dd\u05de\u05df\u05e0\u05e1\u05e2\u05e3\u05e4\u05e5\u05e6\u05e7\u05e8\u05e9\u05ea\ufffd\ufffd\u200e\u200f\ufffd",
            "iso-8859-10": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u0104\u0112\u0122\u012a\u0128\u0136\u00a7\u013b\u0110\u0160\u0166\u017d\u00ad\u016a\u014a\u00b0\u0105\u0113\u0123\u012b\u0129\u0137\u00b7\u013c\u0111\u0161\u0167\u017e\u2015\u016b\u014b\u0100\u00c1\u00c2\u00c3\u00c4\u00c5\u00c6\u012e\u010c\u00c9\u0118\u00cb\u0116\u00cd\u00ce\u00cf\u00d0\u0145\u014c\u00d3\u00d4\u00d5\u00d6\u0168\u00d8\u0172\u00da\u00db\u00dc\u00dd\u00de\u00df\u0101\u00e1\u00e2\u00e3\u00e4\u00e5\u00e6\u012f\u010d\u00e9\u0119\u00eb\u0117\u00ed\u00ee\u00ef\u00f0\u0146\u014d\u00f3\u00f4\u00f5\u00f6\u0169\u00f8\u0173\u00fa\u00fb\u00fc\u00fd\u00fe\u0138",
            "iso-8859-13": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u201d\u00a2\u00a3\u00a4\u201e\u00a6\u00a7\u00d8\u00a9\u0156\u00ab\u00ac\u00ad\u00ae\u00c6\u00b0\u00b1\u00b2\u00b3\u201c\u00b5\u00b6\u00b7\u00f8\u00b9\u0157\u00bb\u00bc\u00bd\u00be\u00e6\u0104\u012e\u0100\u0106\u00c4\u00c5\u0118\u0112\u010c\u00c9\u0179\u0116\u0122\u0136\u012a\u013b\u0160\u0143\u0145\u00d3\u014c\u00d5\u00d6\u00d7\u0172\u0141\u015a\u016a\u00dc\u017b\u017d\u00df\u0105\u012f\u0101\u0107\u00e4\u00e5\u0119\u0113\u010d\u00e9\u017a\u0117\u0123\u0137\u012b\u013c\u0161\u0144\u0146\u00f3\u014d\u00f5\u00f6\u00f7\u0173\u0142\u015b\u016b\u00fc\u017c\u017e\u2019",
            "iso-8859-14": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u1e02\u1e03\u00a3\u010a\u010b\u1e0a\u00a7\u1e80\u00a9\u1e82\u1e0b\u1ef2\u00ad\u00ae\u0178\u1e1e\u1e1f\u0120\u0121\u1e40\u1e41\u00b6\u1e56\u1e81\u1e57\u1e83\u1e60\u1ef3\u1e84\u1e85\u1e61\u00c0\u00c1\u00c2\u00c3\u00c4\u00c5\u00c6\u00c7\u00c8\u00c9\u00ca\u00cb\u00cc\u00cd\u00ce\u00cf\u0174\u00d1\u00d2\u00d3\u00d4\u00d5\u00d6\u1e6a\u00d8\u00d9\u00da\u00db\u00dc\u00dd\u0176\u00df\u00e0\u00e1\u00e2\u00e3\u00e4\u00e5\u00e6\u00e7\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ee\u00ef\u0175\u00f1\u00f2\u00f3\u00f4\u00f5\u00f6\u1e6b\u00f8\u00f9\u00fa\u00fb\u00fc\u00fd\u0177\u00ff",
            "iso-8859-15": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u00a1\u00a2\u00a3\u20ac\u00a5\u0160\u00a7\u0161\u00a9\u00aa\u00ab\u00ac\u00ad\u00ae\u00af\u00b0\u00b1\u00b2\u00b3\u017d\u00b5\u00b6\u00b7\u017e\u00b9\u00ba\u00bb\u0152\u0153\u0178\u00bf\u00c0\u00c1\u00c2\u00c3\u00c4\u00c5\u00c6\u00c7\u00c8\u00c9\u00ca\u00cb\u00cc\u00cd\u00ce\u00cf\u00d0\u00d1\u00d2\u00d3\u00d4\u00d5\u00d6\u00d7\u00d8\u00d9\u00da\u00db\u00dc\u00dd\u00de\u00df\u00e0\u00e1\u00e2\u00e3\u00e4\u00e5\u00e6\u00e7\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ee\u00ef\u00f0\u00f1\u00f2\u00f3\u00f4\u00f5\u00f6\u00f7\u00f8\u00f9\u00fa\u00fb\u00fc\u00fd\u00fe\u00ff",
            "iso-8859-16": "\u0080\u0081\u0082\u0083\u0084\u0085\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u0091\u0092\u0093\u0094\u0095\u0096\u0097\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u0104\u0105\u0141\u20ac\u201e\u0160\u00a7\u0161\u00a9\u0218\u00ab\u0179\u00ad\u017a\u017b\u00b0\u00b1\u010c\u0142\u017d\u201d\u00b6\u00b7\u017e\u010d\u0219\u00bb\u0152\u0153\u0178\u017c\u00c0\u00c1\u00c2\u0102\u00c4\u0106\u00c6\u00c7\u00c8\u00c9\u00ca\u00cb\u00cc\u00cd\u00ce\u00cf\u0110\u0143\u00d2\u00d3\u00d4\u0150\u00d6\u015a\u0170\u00d9\u00da\u00db\u00dc\u0118\u021a\u00df\u00e0\u00e1\u00e2\u0103\u00e4\u0107\u00e6\u00e7\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ee\u00ef\u0111\u0144\u00f2\u00f3\u00f4\u0151\u00f6\u015b\u0171\u00f9\u00fa\u00fb\u00fc\u0119\u021b\u00ff",
            "windows-874": "\u20ac\u0081\u0082\u0083\u0084\u2026\u0086\u0087\u0088\u0089\u008a\u008b\u008c\u008d\u008e\u008f\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u0098\u0099\u009a\u009b\u009c\u009d\u009e\u009f\u00a0\u0e01\u0e02\u0e03\u0e04\u0e05\u0e06\u0e07\u0e08\u0e09\u0e0a\u0e0b\u0e0c\u0e0d\u0e0e\u0e0f\u0e10\u0e11\u0e12\u0e13\u0e14\u0e15\u0e16\u0e17\u0e18\u0e19\u0e1a\u0e1b\u0e1c\u0e1d\u0e1e\u0e1f\u0e20\u0e21\u0e22\u0e23\u0e24\u0e25\u0e26\u0e27\u0e28\u0e29\u0e2a\u0e2b\u0e2c\u0e2d\u0e2e\u0e2f\u0e30\u0e31\u0e32\u0e33\u0e34\u0e35\u0e36\u0e37\u0e38\u0e39\u0e3a\ufffd\ufffd\ufffd\ufffd\u0e3f\u0e40\u0e41\u0e42\u0e43\u0e44\u0e45\u0e46\u0e47\u0e48\u0e49\u0e4a\u0e4b\u0e4c\u0e4d\u0e4e\u0e4f\u0e50\u0e51\u0e52\u0e53\u0e54\u0e55\u0e56\u0e57\u0e58\u0e59\u0e5a\u0e5b\ufffd\ufffd\ufffd\ufffd",
            "windows-1250": "\u20ac\u0081\u201a\u0083\u201e\u2026\u2020\u2021\u0088\u2030\u0160\u2039\u015a\u0164\u017d\u0179\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u0098\u2122\u0161\u203a\u015b\u0165\u017e\u017a\u00a0\u02c7\u02d8\u0141\u00a4\u0104\u00a6\u00a7\u00a8\u00a9\u015e\u00ab\u00ac\u00ad\u00ae\u017b\u00b0\u00b1\u02db\u0142\u00b4\u00b5\u00b6\u00b7\u00b8\u0105\u015f\u00bb\u013d\u02dd\u013e\u017c\u0154\u00c1\u00c2\u0102\u00c4\u0139\u0106\u00c7\u010c\u00c9\u0118\u00cb\u011a\u00cd\u00ce\u010e\u0110\u0143\u0147\u00d3\u00d4\u0150\u00d6\u00d7\u0158\u016e\u00da\u0170\u00dc\u00dd\u0162\u00df\u0155\u00e1\u00e2\u0103\u00e4\u013a\u0107\u00e7\u010d\u00e9\u0119\u00eb\u011b\u00ed\u00ee\u010f\u0111\u0144\u0148\u00f3\u00f4\u0151\u00f6\u00f7\u0159\u016f\u00fa\u0171\u00fc\u00fd\u0163\u02d9",
            "windows-1251": "\u0402\u0403\u201a\u0453\u201e\u2026\u2020\u2021\u20ac\u2030\u0409\u2039\u040a\u040c\u040b\u040f\u0452\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u0098\u2122\u0459\u203a\u045a\u045c\u045b\u045f\u00a0\u040e\u045e\u0408\u00a4\u0490\u00a6\u00a7\u0401\u00a9\u0404\u00ab\u00ac\u00ad\u00ae\u0407\u00b0\u00b1\u0406\u0456\u0491\u00b5\u00b6\u00b7\u0451\u2116\u0454\u00bb\u0458\u0405\u0455\u0457\u0410\u0411\u0412\u0413\u0414\u0415\u0416\u0417\u0418\u0419\u041a\u041b\u041c\u041d\u041e\u041f\u0420\u0421\u0422\u0423\u0424\u0425\u0426\u0427\u0428\u0429\u042a\u042b\u042c\u042d\u042e\u042f\u0430\u0431\u0432\u0433\u0434\u0435\u0436\u0437\u0438\u0439\u043a\u043b\u043c\u043d\u043e\u043f\u0440\u0441\u0442\u0443\u0444\u0445\u0446\u0447\u0448\u0449\u044a\u044b\u044c\u044d\u044e\u044f",
            "windows-1253": "\u20ac\u0081\u201a\u0192\u201e\u2026\u2020\u2021\u0088\u2030\u008a\u2039\u008c\u008d\u008e\u008f\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u0098\u2122\u009a\u203a\u009c\u009d\u009e\u009f\u00a0\u0385\u0386\u00a3\u00a4\u00a5\u00a6\u00a7\u00a8\u00a9\ufffd\u00ab\u00ac\u00ad\u00ae\u2015\u00b0\u00b1\u00b2\u00b3\u0384\u00b5\u00b6\u00b7\u0388\u0389\u038a\u00bb\u038c\u00bd\u038e\u038f\u0390\u0391\u0392\u0393\u0394\u0395\u0396\u0397\u0398\u0399\u039a\u039b\u039c\u039d\u039e\u039f\u03a0\u03a1\ufffd\u03a3\u03a4\u03a5\u03a6\u03a7\u03a8\u03a9\u03aa\u03ab\u03ac\u03ad\u03ae\u03af\u03b0\u03b1\u03b2\u03b3\u03b4\u03b5\u03b6\u03b7\u03b8\u03b9\u03ba\u03bb\u03bc\u03bd\u03be\u03bf\u03c0\u03c1\u03c2\u03c3\u03c4\u03c5\u03c6\u03c7\u03c8\u03c9\u03ca\u03cb\u03cc\u03cd\u03ce\ufffd",
            "windows-1254": "\u20ac\u0081\u201a\u0192\u201e\u2026\u2020\u2021\u02c6\u2030\u0160\u2039\u0152\u008d\u008e\u008f\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u02dc\u2122\u0161\u203a\u0153\u009d\u009e\u0178\u00a0\u00a1\u00a2\u00a3\u00a4\u00a5\u00a6\u00a7\u00a8\u00a9\u00aa\u00ab\u00ac\u00ad\u00ae\u00af\u00b0\u00b1\u00b2\u00b3\u00b4\u00b5\u00b6\u00b7\u00b8\u00b9\u00ba\u00bb\u00bc\u00bd\u00be\u00bf\u00c0\u00c1\u00c2\u00c3\u00c4\u00c5\u00c6\u00c7\u00c8\u00c9\u00ca\u00cb\u00cc\u00cd\u00ce\u00cf\u011e\u00d1\u00d2\u00d3\u00d4\u00d5\u00d6\u00d7\u00d8\u00d9\u00da\u00db\u00dc\u0130\u015e\u00df\u00e0\u00e1\u00e2\u00e3\u00e4\u00e5\u00e6\u00e7\u00e8\u00e9\u00ea\u00eb\u00ec\u00ed\u00ee\u00ef\u011f\u00f1\u00f2\u00f3\u00f4\u00f5\u00f6\u00f7\u00f8\u00f9\u00fa\u00fb\u00fc\u0131\u015f\u00ff",
            "windows-1255": "\u20ac\u0081\u201a\u0192\u201e\u2026\u2020\u2021\u02c6\u2030\u008a\u2039\u008c\u008d\u008e\u008f\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u02dc\u2122\u009a\u203a\u009c\u009d\u009e\u009f\u00a0\u00a1\u00a2\u00a3\u20aa\u00a5\u00a6\u00a7\u00a8\u00a9\u00d7\u00ab\u00ac\u00ad\u00ae\u00af\u00b0\u00b1\u00b2\u00b3\u00b4\u00b5\u00b6\u00b7\u00b8\u00b9\u00f7\u00bb\u00bc\u00bd\u00be\u00bf\u05b0\u05b1\u05b2\u05b3\u05b4\u05b5\u05b6\u05b7\u05b8\u05b9\u05ba\u05bb\u05bc\u05bd\u05be\u05bf\u05c0\u05c1\u05c2\u05c3\u05f0\u05f1\u05f2\u05f3\u05f4\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\ufffd\u05d0\u05d1\u05d2\u05d3\u05d4\u05d5\u05d6\u05d7\u05d8\u05d9\u05da\u05db\u05dc\u05dd\u05de\u05df\u05e0\u05e1\u05e2\u05e3\u05e4\u05e5\u05e6\u05e7\u05e8\u05e9\u05ea\ufffd\ufffd\u200e\u200f\ufffd",
            "windows-1256": "\u20ac\u067e\u201a\u0192\u201e\u2026\u2020\u2021\u02c6\u2030\u0679\u2039\u0152\u0686\u0698\u0688\u06af\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u06a9\u2122\u0691\u203a\u0153\u200c\u200d\u06ba\u00a0\u060c\u00a2\u00a3\u00a4\u00a5\u00a6\u00a7\u00a8\u00a9\u06be\u00ab\u00ac\u00ad\u00ae\u00af\u00b0\u00b1\u00b2\u00b3\u00b4\u00b5\u00b6\u00b7\u00b8\u00b9\u061b\u00bb\u00bc\u00bd\u00be\u061f\u06c1\u0621\u0622\u0623\u0624\u0625\u0626\u0627\u0628\u0629\u062a\u062b\u062c\u062d\u062e\u062f\u0630\u0631\u0632\u0633\u0634\u0635\u0636\u00d7\u0637\u0638\u0639\u063a\u0640\u0641\u0642\u0643\u00e0\u0644\u00e2\u0645\u0646\u0647\u0648\u00e7\u00e8\u00e9\u00ea\u00eb\u0649\u064a\u00ee\u00ef\u064b\u064c\u064d\u064e\u00f4\u064f\u0650\u00f7\u0651\u00f9\u0652\u00fb\u00fc\u200e\u200f\u06d2",
            "windows-1257": "\u20ac\u0081\u201a\u0083\u201e\u2026\u2020\u2021\u0088\u2030\u008a\u2039\u008c\u00a8\u02c7\u00b8\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u0098\u2122\u009a\u203a\u009c\u00af\u02db\u009f\u00a0\ufffd\u00a2\u00a3\u00a4\ufffd\u00a6\u00a7\u00d8\u00a9\u0156\u00ab\u00ac\u00ad\u00ae\u00c6\u00b0\u00b1\u00b2\u00b3\u00b4\u00b5\u00b6\u00b7\u00f8\u00b9\u0157\u00bb\u00bc\u00bd\u00be\u00e6\u0104\u012e\u0100\u0106\u00c4\u00c5\u0118\u0112\u010c\u00c9\u0179\u0116\u0122\u0136\u012a\u013b\u0160\u0143\u0145\u00d3\u014c\u00d5\u00d6\u00d7\u0172\u0141\u015a\u016a\u00dc\u017b\u017d\u00df\u0105\u012f\u0101\u0107\u00e4\u00e5\u0119\u0113\u010d\u00e9\u017a\u0117\u0123\u0137\u012b\u013c\u0161\u0144\u0146\u00f3\u014d\u00f5\u00f6\u00f7\u0173\u0142\u015b\u016b\u00fc\u017c\u017e\u02d9",
            "windows-1258": "\u20ac\u0081\u201a\u0192\u201e\u2026\u2020\u2021\u02c6\u2030\u008a\u2039\u0152\u008d\u008e\u008f\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u02dc\u2122\u009a\u203a\u0153\u009d\u009e\u0178\u00a0\u00a1\u00a2\u00a3\u00a4\u00a5\u00a6\u00a7\u00a8\u00a9\u00aa\u00ab\u00ac\u00ad\u00ae\u00af\u00b0\u00b1\u00b2\u00b3\u00b4\u00b5\u00b6\u00b7\u00b8\u00b9\u00ba\u00bb\u00bc\u00bd\u00be\u00bf\u00c0\u00c1\u00c2\u0102\u00c4\u00c5\u00c6\u00c7\u00c8\u00c9\u00ca\u00cb\u0300\u00cd\u00ce\u00cf\u0110\u00d1\u0309\u00d3\u00d4\u01a0\u00d6\u00d7\u00d8\u00d9\u00da\u00db\u00dc\u01af\u0303\u00df\u00e0\u00e1\u00e2\u0103\u00e4\u00e5\u00e6\u00e7\u00e8\u00e9\u00ea\u00eb\u0301\u00ed\u00ee\u00ef\u0111\u00f1\u0323\u00f3\u00f4\u01a1\u00f6\u00f7\u00f8\u00f9\u00fa\u00fb\u00fc\u01b0\u20ab\u00ff",
            "koi8-r": "\u2500\u2502\u250c\u2510\u2514\u2518\u251c\u2524\u252c\u2534\u253c\u2580\u2584\u2588\u258c\u2590\u2591\u2592\u2593\u2320\u25a0\u2219\u221a\u2248\u2264\u2265\u00a0\u2321\u00b0\u00b2\u00b7\u00f7\u2550\u2551\u2552\u0451\u2553\u2554\u2555\u2556\u2557\u2558\u2559\u255a\u255b\u255c\u255d\u255e\u255f\u2560\u2561\u0401\u2562\u2563\u2564\u2565\u2566\u2567\u2568\u2569\u256a\u256b\u256c\u00a9\u044e\u0430\u0431\u0446\u0434\u0435\u0444\u0433\u0445\u0438\u0439\u043a\u043b\u043c\u043d\u043e\u043f\u044f\u0440\u0441\u0442\u0443\u0436\u0432\u044c\u044b\u0437\u0448\u044d\u0449\u0447\u044a\u042e\u0410\u0411\u0426\u0414\u0415\u0424\u0413\u0425\u0418\u0419\u041a\u041b\u041c\u041d\u041e\u041f\u042f\u0420\u0421\u0422\u0423\u0416\u0412\u042c\u042b\u0417\u0428\u042d\u0429\u0427\u042a",
            "koi8-u": "\u2500\u2502\u250c\u2510\u2514\u2518\u251c\u2524\u252c\u2534\u253c\u2580\u2584\u2588\u258c\u2590\u2591\u2592\u2593\u2320\u25a0\u2219\u221a\u2248\u2264\u2265\u00a0\u2321\u00b0\u00b2\u00b7\u00f7\u2550\u2551\u2552\u0451\u0454\u2554\u0456\u0457\u2557\u2558\u2559\u255a\u255b\u0491\u045e\u255e\u255f\u2560\u2561\u0401\u0404\u2563\u0406\u0407\u2566\u2567\u2568\u2569\u256a\u0490\u040e\u00a9\u044e\u0430\u0431\u0446\u0434\u0435\u0444\u0433\u0445\u0438\u0439\u043a\u043b\u043c\u043d\u043e\u043f\u044f\u0440\u0441\u0442\u0443\u0436\u0432\u044c\u044b\u0437\u0448\u044d\u0449\u0447\u044a\u042e\u0410\u0411\u0426\u0414\u0415\u0424\u0413\u0425\u0418\u0419\u041a\u041b\u041c\u041d\u041e\u041f\u042f\u0420\u0421\u0422\u0423\u0416\u0412\u042c\u042b\u0417\u0428\u042d\u0429\u0427\u042a",
            "macintosh": "\u00c4\u00c5\u00c7\u00c9\u00d1\u00d6\u00dc\u00e1\u00e0\u00e2\u00e4\u00e3\u00e5\u00e7\u00e9\u00e8\u00ea\u00eb\u00ed\u00ec\u00ee\u00ef\u00f1\u00f3\u00f2\u00f4\u00f6\u00f5\u00fa\u00f9\u00fb\u00fc\u2020\u00b0\u00a2\u00a3\u00a7\u2022\u00b6\u00df\u00ae\u00a9\u2122\u00b4\u00a8\u2260\u00c6\u00d8\u221e\u00b1\u2264\u2265\u00a5\u00b5\u2202\u2211\u220f\u03c0\u222b\u00aa\u00ba\u03a9\u00e6\u00f8\u00bf\u00a1\u00ac\u221a\u0192\u2248\u2206\u00ab\u00bb\u2026\u00a0\u00c0\u00c3\u00d5\u0152\u0153\u2013\u2014\u201c\u201d\u2018\u2019\u00f7\u25ca\u00ff\u0178\u2044\u20ac\u2039\u203a\ufb01\ufb02\u2021\u00b7\u201a\u201e\u2030\u00c2\u00ca\u00c1\u00cb\u00c8\u00cd\u00ce\u00cf\u00cc\u00d3\u00d4\uf8ff\u00d2\u00da\u00db\u00d9\u0131\u02c6\u02dc\u00af\u02d8\u02d9\u02da\u00b8\u02dd\u02db\u02c7",
        };
        // iso-8859-8-i shares the iso-8859-8 decoder index; only the
        // reported encoding name differs.
        singleByteTables["iso-8859-8-i"] = singleByteTables["iso-8859-8"];

        class TextDecoder {
            #encoding;
            #fatal;
            #ignoreBOM;
            #bomSeen = false;
            #pending = new makeUint8Array(0);

            constructor(label = "utf-8", options = {}) {
                this.#encoding = normalizeLabel(stringCoerce(label));
                // fatal, ignoreBOM, and stream follow Web IDL dictionary lookup,
                // including inherited properties.
                this.#fatal = !!options?.fatal;
                this.#ignoreBOM = !!options?.ignoreBOM;
            }

            get encoding() { return this.#encoding; }
            get fatal() { return this.#fatal; }
            get ignoreBOM() { return this.#ignoreBOM; }

            #invalid() {
                if (!this.#fatal) return "\ufffd";
                this.#reset();
                throw encodingError(makeTypeError, "ERR_ENCODING_INVALID_ENCODED_DATA",
                    `The encoded data was not valid for encoding ${this.#encoding}`);
            }

            #reset() {
                this.#bomSeen = false;
                this.#pending = new makeUint8Array(0);
            }

            #retain(bytes, start, length) {
                const suffix = new makeUint8Array(length - start);
                for (let i = start; i < length; i++) suffix[i - start] = bytes[i];
                this.#pending = suffix;
            }

            // Slab-based single-byte decode: fill code-unit chunks and build
            // each chunk with one String.fromCharCode call instead of
            // appending one character per input byte. `table` is null only
            // for x-user-defined, whose high half is formula-based.
            #decodeSingleByte(bytes, length, table) {
                const parts = [];
                for (let start = 0; start < length; start += 8192) {
                    const end = start + 8192 < length ? start + 8192 : length;
                    // Typed-array slab + defineDataProp appends: neither
                    // an indexed assignment on a plain array (which a
                    // polluted `Object.prototype[0]` setter could
                    // intercept) nor prototype dispatch is involved (R2).
                    const codes = new makeUint16Array(end - start);
                    for (let i = start; i < end; i++) {
                        const byte = bytes[i];
                        let code;
                        if (byte < 0x80) {
                            code = byte;
                        } else if (table === null) {
                            code = 0xf780 + byte - 0x80;
                        } else {
                            code = stringCharCodeAt(table, byte - 0x80);
                            // Unmapped index entries are U+FFFD in the
                            // tables; fatal mode must reject them like
                            // Node (ERR_ENCODING_INVALID_ENCODED_DATA).
                            if (code === 0xfffd) this.#invalid();
                        }
                        codes[i - start] = code;
                    }
                    defineDataProp(parts, parts.length, reflectApplyIntrinsic(stringFromCharCode, null, codes));
                }
                return arrayJoin(parts, "");
            }

            #decodeUtf16(bytes, length, stream) {
                const bigEndian = this.#encoding === "utf-16be";
                const unitAt = (i) => bigEndian
                    ? (bytes[i] << 8) | bytes[i + 1]
                    : bytes[i] | (bytes[i + 1] << 8);
                // Collect code units into one typed array and stringify in
                // slabs, instead of one concatenation per code unit.
                const units = new makeUint16Array((length >> 1) + 1);
                let outIndex = 0;
                let i = 0;
                while (i + 1 < length) {
                    const unit = unitAt(i);
                    if (unit >= 0xd800 && unit <= 0xdbff) {
                        if (i + 3 >= length) break;
                        const next = unitAt(i + 2);
                        if (next >= 0xdc00 && next <= 0xdfff) {
                            units[outIndex++] = unit;
                            units[outIndex++] = next;
                            i += 4;
                            continue;
                        }
                        // Report the high surrogate, then decode the next unit afresh.
                        this.#invalid();
                        units[outIndex++] = 0xfffd;
                    } else if (unit >= 0xdc00 && unit <= 0xdfff) {
                        this.#invalid();
                        units[outIndex++] = 0xfffd;
                    } else {
                        units[outIndex++] = unit;
                    }
                    i += 2;
                }
                if (i < length) {
                    // At most one high surrogate and one odd byte remain (0–3 bytes).
                    if (stream) this.#retain(bytes, i, length);
                    else {
                        this.#invalid();
                        units[outIndex++] = 0xfffd;
                    }
                }
                const parts = [];
                for (let start = 0; start < outIndex; start += 8192) {
                    const end = start + 8192 < outIndex ? start + 8192 : outIndex;
                    const codes = new makeUint16Array(end - start);
                    for (let index = start; index < end; index++) codes[index - start] = units[index];
                    defineDataProp(parts, parts.length, reflectApplyIntrinsic(stringFromCharCode, null, codes));
                }
                return arrayJoin(parts, "");
            }

            decode(input, options) {
                const stream = !!options?.stream;
                let bytes = input === undefined ? new makeUint8Array(0) : readViewSlice(input);
                if (bytes === null) {
                    if (!isRealArrayBuffer(input)) {
                        throw encodingError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                            "The \"list\" argument must be an instance of SharedArrayBuffer, ArrayBuffer or ArrayBufferView.");
                    }
                    // Pin the view to the SAB's current byte length so a
                    // growable SAB resized after this snapshot cannot
                    // change the decoded range (R3 bonus hardening).
                    let sabLength;
                    try {
                        sabLength = (sabByteLengthOf !== null && sabByteLengthOf !== undefined)
                            ? sabByteLengthOf(input)
                            : undefined;
                    } catch {
                        sabLength = undefined;
                    }
                    bytes = sabLength === undefined
                        ? new makeUint8Array(input)
                        : new makeUint8Array(input, 0, sabLength);
                }
                // Host decode ops borrow non-shared memory and reject
                // SharedArrayBuffer-backed views; copy those bytes into a
                // fresh ArrayBuffer-backed view first (NUTIL-29). Node
                // accepts SAB-backed inputs here.
                // Brand check and snapshot copy are SEPARATE: copy errors
                // (growable SAB resized mid-snapshot, OOM) propagate
                // cleanly and never fall through to live SAB decoding,
                // and the byte-limit check runs BEFORE copying so an
                // oversized SAB rejects without a giant allocation
                // (Audit M-2).
                let length = taByteLengthOf(bytes);
                const pendingLength = taByteLengthOf(this.#pending);
                let sharedBacked = false;
                if (sabByteLengthOf !== null && sabByteLengthOf !== undefined) {
                    try {
                        sabByteLengthOf(taBufferOf(bytes));
                        sharedBacked = true;
                    } catch {
                        sharedBacked = false;
                    }
                }
                if (sharedBacked) {
                    if (length + pendingLength > maxDecodeBytes) {
                        if (!stream) this.#reset();
                        throw encodingError(makeRangeError, "ERR_OUT_OF_RANGE", "BufferSource exceeds the byte limit");
                    }
                    try {
                        bytes = copyBytes(bytes);
                    } catch (copyErr) {
                        if (!stream) this.#reset();
                        throw copyErr;
                    }
                    length = taByteLengthOf(bytes);
                }
                if (stream && length === 0) return "";
                try {
                    if (length + pendingLength > maxDecodeBytes) {
                        throw encodingError(makeRangeError, "ERR_OUT_OF_RANGE", "BufferSource exceeds the byte limit");
                    }
                    if (pendingLength !== 0) {
                        const combined = new makeUint8Array(pendingLength + length);
                        typedArraySet(combined, this.#pending);
                        typedArraySet(combined, bytes, pendingLength);
                        bytes = combined;
                        length += pendingLength;
                        this.#pending = new makeUint8Array(0);
                    }
                    let out = "";
                    // UTF-8/UTF-16 are resolved by encoding name BEFORE
                    // the single-byte table lookup (R2, Sec M1): even a
                    // polluted prototype entry for "utf-8" can never be
                    // mistaken for a single-byte table. The table itself
                    // is null-prototype and only consulted via hasOwn.
                    if (this.#encoding === "utf-8") {
                        const end = stream && length !== 0 ? utf8End(bytes, length) : length;
                        if (end !== length) {
                            this.#retain(bytes, end, length);
                            bytes = new makeUint8Array(taBufferOf(bytes), taByteOffsetOf(bytes), end);
                        }
                        out = decodeUtf8(bytes, this.#fatal);
                        if (out === null || out === undefined) out = this.#invalid();
                    } else if (this.#encoding === "utf-16le" || this.#encoding === "utf-16be") {
                        out = this.#decodeUtf16(bytes, length, stream);
                    } else if (this.#encoding === "x-user-defined") {
                        return this.#decodeSingleByte(bytes, length, null);
                    } else if (hasOwn(singleByteTables, this.#encoding)) {
                        return this.#decodeSingleByte(bytes, length, singleByteTables[this.#encoding]);
                    } else {
                        out = this.#decodeUtf16(bytes, length, stream);
                    }
                    if (!this.#ignoreBOM && !this.#bomSeen && out.length > 0) {
                        this.#bomSeen = true;
                        if (stringCharCodeAt(out, 0) === 0xfeff) out = stringSlice(out, 1);
                    }
                    return out;
                } finally {
                    if (!stream) this.#reset();
                }
            }
        }

        return { TextEncoder, TextDecoder };
    }
