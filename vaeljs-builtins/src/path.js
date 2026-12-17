function createVaelPath(host) {
    "use strict";

    // Intrinsics come from the bootstrap-captured host bag when the runtime
    // supplies one, so code running before the first `vael:path` import cannot
    // poison the lazy factory. The fallback keeps direct factory evaluation
    // (tests and embedding) working.
    const hostIntrinsics =
        host !== null &&
        host !== undefined &&
        host.intrinsics &&
        typeof host.intrinsics === "object"
            ? host.intrinsics
            : null;
    function bindCall(fn) {
      return Function.prototype.call.bind(fn);
    }
    function pickIntrinsic(name, fallback) {
      if (hostIntrinsics !== null) {
        const candidate = hostIntrinsics[name];
        if (typeof candidate === "function") return candidate;
      }
      return fallback();
    }
    const NativeError = pickIntrinsic("NativeError", () => Error);
    const NativeTypeError = pickIntrinsic("NativeTypeError", () => TypeError);
    const NativeRangeError = pickIntrinsic("RangeError", () => RangeError);
    const NativeRegExp = pickIntrinsic("NativeRegExp", () => RegExp);
    const defineProperty = pickIntrinsic("defineProperty", () => Object.defineProperty);
    const freeze = pickIntrinsic("freeze", () => Object.freeze);
    const objectCreate = pickIntrinsic("objectCreate", () => Object.create);
    const getOwnPropertyDescriptor = pickIntrinsic(
      "getOwnPropertyDescriptor",
      () => Object.getOwnPropertyDescriptor,
    );
    const isArray = pickIntrinsic("isArray", () => Array.isArray);
    const isSafeInteger = pickIntrinsic("isSafeInteger", () => Number.isSafeInteger);
    const hasOwn = pickIntrinsic("hasOwn", () => bindCall(Object.prototype.hasOwnProperty));
    const fnCall = pickIntrinsic("fnCall", () => bindCall(Function.prototype.call));
    const charCodeAt = pickIntrinsic("charCodeAt", () => bindCall(String.prototype.charCodeAt));
    const slice = pickIntrinsic("slice", () => bindCall(String.prototype.slice));
    const split = pickIntrinsic("split", () => bindCall(String.prototype.split));
    const lower = pickIntrinsic("lower", () => bindCall(String.prototype.toLowerCase));
    const indexOf = pickIntrinsic("indexOf", () => bindCall(String.prototype.indexOf));
    const lastIndexOf = pickIntrinsic(
      "lastIndexOf",
      () => bindCall(String.prototype.lastIndexOf),
    );
    const joinArray = pickIntrinsic("joinArray", () => bindCall(Array.prototype.join));
    const sliceArray = pickIntrinsic("sliceArray", () => bindCall(Array.prototype.slice));

    if (!host || typeof host.isWindows !== "boolean" || typeof host.readCwd !== "function") {
        throw new NativeTypeError(
            "vael:path host requires an isWindows boolean and a readCwd function",
        );
    }
    const hostWindows = host.isWindows;
    const rawReadCwd = host.readCwd;
    function readCwd() {
        const directory = rawReadCwd();
        return directory === undefined ? null : directory;
    }


    // Null-prototype integer-indexed lists avoid Array.prototype numeric
    // setters while still working with captured generic Array.prototype.join.
    function newList() {
      const list = objectCreate(null);
      list.length = 0;
      return list;
    }

    function listPush(list, value) {
      const index = list.length;
      list[index] = value;
      list.length = index + 1;
    }

    const SLASH = 47;
    const BACKSLASH = 92;
    const DOT = 46;
    const COLON = 58;

    function isPosixSeparator(code) {
      return code === SLASH;
    }

    function isWin32Separator(code) {
      return code === SLASH || code === BACKSLASH;
    }

    /** True for an ASCII letter, the only drive-letter form Windows accepts. */
    function isDeviceRoot(code) {
      return (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
    }

    // A `:` at the end of a component, or followed by a separator, can make
    // Windows interpret a relative result as a drive/stream-qualified path.
    // Guarding this prevents CVE-2024-36139-style normalization escapes.
    function hasWin32TrailingColon(value) {
      let index = indexOf(value, ':');
      while (index !== -1) {
        if (
          index === value.length - 1 ||
          isWin32Separator(charCodeAt(value, index + 1))
        ) {
          return true;
        }
        index = indexOf(value, ':', index + 1);
      }
      return false;
    }

    function startsWithWin32Drive(value) {
      return (
        value.length >= 2 &&
        isDeviceRoot(charCodeAt(value, 0)) &&
        charCodeAt(value, 1) === COLON
      );
    }

    // True when the whole path is a recognized UNC root: exactly two leading
    // separators, a non-empty server, at least one separator, a non-empty share,
    // and nothing after the share except separators. This is the same root that
    // `parse` reports as `{root, dir, base: '', ext: '', name: ''}`. A run of
    // three or more leading separators is not a UNC root.
    function isWin32UncRootOnly(path) {
      const length = path.length;
      if (length < 4) return false;
      if (
        !isWin32Separator(charCodeAt(path, 0)) ||
        !isWin32Separator(charCodeAt(path, 1))
      ) {
        return false;
      }

      let index = 2;
      const serverStart = index;
      while (index < length && !isWin32Separator(charCodeAt(path, index))) ++index;
      if (index === serverStart || index >= length) return false;

      const separatorStart = index;
      while (index < length && isWin32Separator(charCodeAt(path, index))) ++index;
      if (index === separatorStart || index >= length) return false;

      const shareStart = index;
      while (index < length && !isWin32Separator(charCodeAt(path, index))) ++index;
      if (index === shareStart) return false;

      while (index < length) {
        if (!isWin32Separator(charCodeAt(path, index))) return false;
        ++index;
      }
      return true;
    }

    function assertString(value, name) {
      if (typeof value !== 'string')
        throw new NativeTypeError(name + ' must be a string');
      if (indexOf(value, '\u0000') !== -1)
        throw new NativeTypeError(name + ' must not contain a NUL character');
      return value;
    }

    function assertPath(value) {
      return assertString(value, 'path');
    }

    function assertSuffix(value) {
      return assertString(value, 'suffix');
    }

    // Resolve `.` and `..` segments. `allowAboveRoot` decides whether a `..` with
    // no preceding segment is kept. A trailing separator is not handled here.
    function normalizeString(path, allowAboveRoot, separator, isSeparator) {
      const parts = newList();
      function processSegment(segment) {
        if (segment.length === 0) return;
        if (segment.length === 1 && charCodeAt(segment, 0) === DOT) return;
        if (
          segment.length === 2 &&
          charCodeAt(segment, 0) === DOT &&
          charCodeAt(segment, 1) === DOT
        ) {
          if (parts.length > 0 && parts[parts.length - 1] !== '..') {
            parts.length -= 1;
            return;
          }
          if (allowAboveRoot) listPush(parts, '..');
          return;
        }
        listPush(parts, segment);
      }
      const length = path.length;
      let segmentStart = 0;
      for (let i = 0; i < length; ++i) {
        if (isSeparator(charCodeAt(path, i))) {
          processSegment(slice(path, segmentStart, i));
          segmentStart = i + 1;
        }
      }
      if (length > 0 && !isSeparator(charCodeAt(path, length - 1))) {
        processSegment(slice(path, segmentStart, length));
      }
      return joinArray(parts, separator);
    }

    // Remove trailing separators without shortening the root. `minimum` is the
    // number of leading code units that belong to the root.
    function stripTrailingSeparators(segment, isSeparator, minimum) {
      let end = segment.length;
      for (let i = segment.length - 1; i >= minimum; --i) {
        if (!isSeparator(charCodeAt(segment, i))) break;
        end = i;
      }
      return slice(segment, 0, end);
    }

    function stripSuffix(name, suffix) {
      if (suffix.length === 0 || suffix.length >= name.length) return name;
      const offset = name.length - suffix.length;
      for (let i = suffix.length - 1; i >= 0; --i) {
        if (charCodeAt(name, offset + i) !== charCodeAt(suffix, i)) return name;
      }
      return slice(name, 0, -suffix.length);
    }

    function basenamePath(path, suffix, isSeparator, start) {
      let end = path.length;
      while (end > 0 && isSeparator(charCodeAt(path, end - 1))) end--;

      if (end <= start) return '';

      let nameStart = end - 1;
      while (nameStart > start && !isSeparator(charCodeAt(path, nameStart - 1)))
        nameStart--;

      return stripSuffix(slice(path, nameStart, end), suffix);
    }

    function extnamePath(path, isSeparator, start) {
      let startDot = -1;
      let startPart = start;
      let end = -1;
      let matchedSlash = true;
      let preDotState = 0;

      for (let i = path.length - 1; i >= start; --i) {
        const code = charCodeAt(path, i);
        if (isSeparator(code)) {
          if (!matchedSlash) {
            startPart = i + 1;
            break;
          }
          continue;
        }
        if (end === -1) {
          matchedSlash = false;
          end = i + 1;
        }
        if (code === DOT) {
          if (startDot === -1) startDot = i;
          else if (preDotState !== 1) preDotState = 1;
        } else if (startDot !== -1) {
          preDotState = -1;
        }
      }

      if (
        startDot === -1 ||
        end === -1 ||
        preDotState === 0 ||
        (preDotState === 1 && startDot === end - 1 && startDot === startPart + 1)
      ) {
        return '';
      }
      return slice(path, startDot, end);
    }

    function formatPath(separator, pathObject) {
      if (
        pathObject === null ||
        typeof pathObject !== 'object' ||
        isArray(pathObject)
      ) {
        throw new NativeTypeError('pathObject must be an object');
      }

      // Snapshot every own descriptor before invoking any user getter so a
      // reentrant getter cannot change the fields later reads observe.
      const rootDescriptor = getOwnPropertyDescriptor(pathObject, 'root');
      const dirDescriptor = getOwnPropertyDescriptor(pathObject, 'dir');
      const baseDescriptor = getOwnPropertyDescriptor(pathObject, 'base');
      const nameDescriptor = getOwnPropertyDescriptor(pathObject, 'name');
      const extDescriptor = getOwnPropertyDescriptor(pathObject, 'ext');

      const root = readField(pathObject, rootDescriptor, 'root');
      const dirValue = readField(pathObject, dirDescriptor, 'dir');
      const baseValue = readField(pathObject, baseDescriptor, 'base');
      const name = readField(pathObject, nameDescriptor, 'name');
      const ext = readField(pathObject, extDescriptor, 'ext');

      const dir = dirValue.length > 0 ? dirValue : root;
      const base = baseValue.length > 0 ? baseValue : name + ext;

      if (dir.length === 0) return base;
      if (dir === root) return dir + base;
      return dir + separator + base;
    }

    // Only own properties are read. Existing `path.test.js` and the native path
    // suite require an own getter's result (and thrown exception) to propagate,
    // so an own accessor is invoked once with the object as receiver; a
    // setter-only accessor is treated as absent. Inherited fields are ignored.
    function readField(pathObject, descriptor, name) {
      let value = undefined;
      if (descriptor !== undefined) {
        if (hasOwn(descriptor, 'get') || hasOwn(descriptor, 'set')) {
          const getter = hasOwn(descriptor, 'get') ? descriptor.get : undefined;
          if (typeof getter === 'function') value = fnCall(getter, pathObject);
        } else if (hasOwn(descriptor, 'value')) {
          value = descriptor.value;
        }
      }
      if (value === undefined) return '';
      return assertString(value, name);
    }

    function normalizePosix(path) {
      return normalizePosixText(assertPath(path));
    }

    function normalizePosixText(path) {
      const absolute = path.length > 0 && isPosixSeparator(charCodeAt(path, 0));
      const trailing =
        path.length > 0 && isPosixSeparator(charCodeAt(path, path.length - 1));

      let tail = normalizeString(path, !absolute, '/', isPosixSeparator);
      if (tail.length === 0 && !absolute) tail = '.';
      if (tail.length > 0 && trailing) tail += '/';

      return absolute ? '/' + tail : tail;
    }

    function joinPosix(...paths) {
      const parts = newList();
      for (let i = 0; i < paths.length; i++) {
        const part = assertPath(paths[i]);
        if (part.length > 0) listPush(parts, part);
      }
      if (parts.length === 0) return '.';
      return normalizePosix(joinArray(parts, '/'));
    }

    function basenamePosix(path, suffix = '') {
      assertPath(path);
      assertSuffix(suffix);
      return basenamePath(path, suffix, isPosixSeparator, 0);
    }

    function dirnamePosix(path) {
      assertPath(path);

      let end = -1;
      let matchedNonSeparator = false;
      for (let i = path.length - 1; i >= 1; --i) {
        if (isPosixSeparator(charCodeAt(path, i))) {
          if (matchedNonSeparator) {
            end = i;
            break;
          }
        } else {
          matchedNonSeparator = true;
        }
      }

      const absolute = path.length > 0 && isPosixSeparator(charCodeAt(path, 0));
      if (end === -1) return absolute ? '/' : '.';

      return stripTrailingSeparators(
        slice(path, 0, end),
        isPosixSeparator,
        absolute ? 1 : 0,
      );
    }

    function extnamePosix(path) {
      assertPath(path);
      return extnamePath(path, isPosixSeparator, 0);
    }

    function isAbsolutePosix(path) {
      assertPath(path);
      return path.length > 0 && isPosixSeparator(charCodeAt(path, 0));
    }

    function parsePosix(path) {
      assertPath(path);

      const result = { root: '', dir: '', base: '', ext: '', name: '' };
      if (path.length === 0) return result;

      const absolute = isPosixSeparator(charCodeAt(path, 0));
      let start;
      if (absolute) {
        result.root = '/';
        start = 1;
      } else {
        start = 0;
      }

      let startDot = -1;
      let startPart = 0;
      let end = -1;
      let matchedSlash = true;
      let preDotState = 0;

      for (let i = path.length - 1; i >= start; --i) {
        const code = charCodeAt(path, i);
        if (isPosixSeparator(code)) {
          if (!matchedSlash) {
            startPart = i + 1;
            break;
          }
          continue;
        }
        if (end === -1) {
          matchedSlash = false;
          end = i + 1;
        }
        if (code === DOT) {
          if (startDot === -1) startDot = i;
          else if (preDotState !== 1) preDotState = 1;
        } else if (startDot !== -1) {
          preDotState = -1;
        }
      }

      if (
        startDot === -1 ||
        end === -1 ||
        preDotState === 0 ||
        (preDotState === 1 && startDot === end - 1 && startDot === startPart + 1)
      ) {
        if (end !== -1) {
          const componentStart = startPart === 0 && absolute ? 1 : startPart;
          result.base = result.name = slice(path, componentStart, end);
        }
      } else {
        const componentStart = startPart === 0 && absolute ? 1 : startPart;
        result.name = slice(path, componentStart, startDot);
        result.base = slice(path, componentStart, end);
        result.ext = slice(path, startDot, end);
      }

      if (startPart > 0) {
        result.dir = stripTrailingSeparators(
          slice(path, 0, startPart - 1),
          isPosixSeparator,
          absolute ? 1 : 0,
        );
      } else if (absolute) {
        result.dir = '/';
      }

      return result;
    }

    function formatPosix(pathObject) {
      return formatPath('/', pathObject);
    }

    function normalizeWin32(path) {
      return normalizeWin32Text(assertPath(path));
    }

    // One Windows root parser shared by normalize, resolve, parse, dirname,
    // basename, and extname. Namespaced UNC roots (`\\?\UNC\server\share` and
    // `\\.\UNC\server\share`) consume the server and share as the device root
    // so `..` cannot climb above them and the share name is never split as a
    // file component.
    function parseWin32Root(path) {
      const length = path.length;
      const info = {
        kind: 'none',
        rootEnd: 0,
        parseRootEnd: 0,
        root: '',
        device: '',
        deviceEnd: 0,
        drive: '',
        absolute: false,
        sepAfterRoot: false,
        rootOnly: false,
        namespacedUncInvalid: false,
      };
      if (length === 0) return info;
      const first = charCodeAt(path, 0);
      if (isWin32Separator(first)) {
        if (length > 1 && isWin32Separator(charCodeAt(path, 1))) {
          const marker = length > 2 ? charCodeAt(path, 2) : -1;
          if (
            length > 3 &&
            (marker === 63 || marker === DOT) &&
            isWin32Separator(charCodeAt(path, 3))
          ) {
            const prefix = '\\\\' + slice(path, 2, 3) + '\\';
            if (
              length >= 6 &&
              isDeviceRoot(charCodeAt(path, 4)) &&
              charCodeAt(path, 5) === COLON
            ) {
              const drive = slice(path, 4, 6);
              const sepAfter = length > 6 && isWin32Separator(charCodeAt(path, 6));
              info.kind = 'namespacedDrive';
              info.drive = drive;
              info.device = prefix + drive;
              info.deviceEnd = 6;
              info.absolute = true;
              info.sepAfterRoot = sepAfter;
              info.rootEnd = 6;
              info.parseRootEnd = sepAfter ? 7 : 6;
              info.root = slice(path, 0, info.parseRootEnd);
              return info;
            }
            const componentEnd = win32ComponentEnd(path, 4);
            const component = slice(path, 4, componentEnd);
            if (componentEnd > 4 && lower(component) === 'unc') {
              let cursor = skipWin32Separators(path, componentEnd);
              const hostStart = cursor;
              const hostEnd = win32ComponentEnd(path, hostStart);
              cursor = skipWin32Separators(path, hostEnd);
              const volumeStart = cursor;
              const volumeEnd = win32ComponentEnd(path, volumeStart);
              if (hostStart === hostEnd || volumeStart === volumeEnd) {
                info.kind = 'namespacedUncInvalid';
                info.namespacedUncInvalid = true;
                info.absolute = true;
                return info;
              }
              const host = slice(path, hostStart, hostEnd);
              const share = slice(path, volumeStart, volumeEnd);
              const device = prefix + 'UNC\\' + host + '\\' + share;
              let rootOnly = true;
              for (let i = volumeEnd; i < length; i++) {
                if (!isWin32Separator(charCodeAt(path, i))) {
                  rootOnly = false;
                  break;
                }
              }
              const sepAfter =
                volumeEnd < length && isWin32Separator(charCodeAt(path, volumeEnd));
              info.kind = 'namespacedUnc';
              info.device = device;
              info.deviceEnd = volumeEnd;
              info.absolute = true;
              info.rootEnd = volumeEnd;
              info.parseRootEnd = sepAfter ? volumeEnd + 1 : volumeEnd;
              info.root = sepAfter ? slice(path, 0, volumeEnd + 1) : device + '\\';
              info.rootOnly = rootOnly;
              info.sepAfterRoot = true;
              return info;
            }
            if (componentEnd > 4) {
              const device = prefix + component;
              let rootOnly = true;
              for (let i = componentEnd; i < length; i++) {
                if (!isWin32Separator(charCodeAt(path, i))) {
                  rootOnly = false;
                  break;
                }
              }
              const sepAfter =
                componentEnd < length && isWin32Separator(charCodeAt(path, componentEnd));
              info.kind = 'unc';
              info.device = device;
              info.deviceEnd = componentEnd;
              info.absolute = true;
              info.rootEnd = componentEnd;
              info.parseRootEnd = sepAfter ? componentEnd + 1 : componentEnd;
              info.root = slice(path, 0, info.parseRootEnd);
              info.rootOnly = rootOnly;
              info.sepAfterRoot = sepAfter;
              return info;
            }
          }
          if (length > 2 && !isWin32Separator(charCodeAt(path, 2))) {
            const serverStart = 2;
            const serverEnd = win32ComponentEnd(path, serverStart);
            const cursor = skipWin32Separators(path, serverEnd);
            const shareStart = cursor;
            const shareEnd = win32ComponentEnd(path, shareStart);
            if (serverEnd > serverStart && shareEnd > shareStart) {
              const server = slice(path, serverStart, serverEnd);
              const share = slice(path, shareStart, shareEnd);
              const device = '\\\\' + server + '\\' + share;
              let rootOnly = true;
              for (let i = shareEnd; i < length; i++) {
                if (!isWin32Separator(charCodeAt(path, i))) {
                  rootOnly = false;
                  break;
                }
              }
              const sepAfter =
                shareEnd < length && isWin32Separator(charCodeAt(path, shareEnd));
              info.kind = 'unc';
              info.device = device;
              info.deviceEnd = shareEnd;
              info.absolute = true;
              info.rootEnd = shareEnd;
              info.parseRootEnd = sepAfter ? shareEnd + 1 : shareEnd;
              info.root = slice(path, 0, info.parseRootEnd);
              info.rootOnly = rootOnly;
              info.sepAfterRoot = sepAfter;
              return info;
            }
          }
          info.kind = 'rooted';
          info.absolute = true;
          info.rootEnd = 1;
          info.parseRootEnd = 1;
          info.root = slice(path, 0, 1);
          return info;
        }
        info.kind = 'rooted';
        info.absolute = true;
        info.rootEnd = 1;
        info.parseRootEnd = 1;
        info.root = slice(path, 0, 1);
        return info;
      }
      if (length > 1 && isDeviceRoot(first) && charCodeAt(path, 1) === COLON) {
        const drive = slice(path, 0, 2);
        const sepAfter = length > 2 && isWin32Separator(charCodeAt(path, 2));
        info.kind = 'drive';
        info.drive = drive;
        info.device = drive;
        info.deviceEnd = 2;
        info.absolute = sepAfter;
        info.sepAfterRoot = sepAfter;
        info.rootEnd = sepAfter ? 3 : 2;
        info.parseRootEnd = info.rootEnd;
        info.root = slice(path, 0, info.parseRootEnd);
        return info;
      }
      return info;
    }

    function normalizeWin32Text(path) {
      const length = path.length;
      const rootInfo = parseWin32Root(path);
      if (rootInfo.namespacedUncInvalid) {
        throw pathError(
          'PATH_WINDOWS_ROOT',
          'provide a server and share for a namespaced UNC path',
        );
      }
      const device = rootInfo.device === '' ? undefined : rootInfo.device;
      const absolute = rootInfo.absolute;
      const rootEnd = rootInfo.rootEnd;

      let tail;
      if (rootEnd < length) {
        tail = normalizeString(
          slice(path, rootEnd),
          !absolute,
          '\\',
          isWin32Separator,
        );
      } else {
        tail = '';
      }

      if (tail.length === 0 && !absolute) tail = '.';
      if (tail.length > 0 && isWin32Separator(charCodeAt(path, length - 1)))
        tail += '\\';

      if (device === undefined) {
        if (absolute) return tail.length > 0 ? '\\' + tail : '\\';
        if (
          indexOf(path, ':') !== -1 &&
          (startsWithWin32Drive(tail) || hasWin32TrailingColon(path))
        ) {
          return '.\\' + tail;
        }
        return tail;
      }
      if (
        rootInfo.kind === 'namespacedDrive' &&
        !rootInfo.sepAfterRoot &&
        tail.length === 0
      ) {
        return device;
      }
      if (absolute) return tail.length > 0 ? device + '\\' + tail : device + '\\';
      return device + tail;
    }

    function joinWin32(...paths) {
      const parts = newList();
      for (let i = 0; i < paths.length; i++) {
        const part = assertPath(paths[i]);
        if (part.length > 0) listPush(parts, part);
      }
      return joinWin32Parts(parts);
    }

    function joinWin32Parts(parts) {
      if (parts.length === 0) return '.';

      let needsReplace = true;
      let slashCount = 0;
      const firstPart = parts[0];
      if (isWin32Separator(charCodeAt(firstPart, 0))) {
        ++slashCount;
        if (firstPart.length > 1) {
          if (isWin32Separator(charCodeAt(firstPart, 1))) {
            ++slashCount;
            if (firstPart.length > 2) {
              if (isWin32Separator(charCodeAt(firstPart, 2))) ++slashCount;
              else needsReplace = false;
            }
          }
        }
      }

      let joined = joinArray(parts, '\\');
      if (needsReplace) {
        for (; slashCount < joined.length; ++slashCount) {
          if (!isWin32Separator(charCodeAt(joined, slashCount))) break;
        }
        if (slashCount >= 2) joined = '\\' + slice(joined, slashCount);
      }

      return normalizeWin32(joined);
    }

    function basenameWin32(path, suffix = '') {
      assertPath(path);
      assertSuffix(suffix);
      const rootInfo = parseWin32Root(path);
      if (rootInfo.namespacedUncInvalid) {
        throw pathError(
          'PATH_WINDOWS_ROOT',
          'provide a server and share for a namespaced UNC path',
        );
      }
      if (rootInfo.rootEnd >= path.length) return '';
      if (
        (rootInfo.kind === 'unc' || rootInfo.kind === 'namespacedUnc') &&
        rootInfo.rootOnly
      ) {
        return '';
      }
      return basenamePath(path, suffix, isWin32Separator, rootInfo.rootEnd);
    }

    function dirnameWin32(path) {
      assertPath(path);
      const rootInfo = parseWin32Root(path);
      if (rootInfo.namespacedUncInvalid) {
        throw pathError(
          'PATH_WINDOWS_ROOT',
          'provide a server and share for a namespaced UNC path',
        );
      }
      const length = path.length;
      if (length === 0) return '.';
      const offset =
        rootInfo.kind === 'namespacedUnc' ? rootInfo.rootEnd : rootInfo.parseRootEnd;
      let end = -1;
      let matchedSlash = true;
      for (let i = length - 1; i >= offset; --i) {
        if (isWin32Separator(charCodeAt(path, i))) {
          if (!matchedSlash) {
            end = i;
            break;
          }
        } else {
          matchedSlash = false;
        }
      }

      if (end === -1) {
        if (rootInfo.kind === 'none') return '.';
        return slice(path, 0, offset);
      }

      return stripTrailingSeparators(
        slice(path, 0, end),
        isWin32Separator,
        offset,
      );
    }

    function extnameWin32(path) {
      assertPath(path);
      const rootInfo = parseWin32Root(path);
      if (rootInfo.namespacedUncInvalid) {
        throw pathError(
          'PATH_WINDOWS_ROOT',
          'provide a server and share for a namespaced UNC path',
        );
      }
      if (
        (rootInfo.kind === 'unc' || rootInfo.kind === 'namespacedUnc') &&
        rootInfo.rootOnly
      ) {
        return '';
      }

      let start = 0;
      if (rootInfo.kind === 'namespacedDrive') {
        start = rootInfo.rootEnd;
      } else if (
        path.length >= 2 &&
        charCodeAt(path, 1) === COLON &&
        isDeviceRoot(charCodeAt(path, 0))
      ) {
        start = 2;
      }
      return extnamePath(path, isWin32Separator, start);
    }

    function isAbsoluteWin32(path) {
      assertPath(path);

      const length = path.length;
      if (length === 0) return false;

      const code = charCodeAt(path, 0);
      if (isWin32Separator(code)) return true;
      if (
        isDeviceRoot(code) &&
        length > 2 &&
        charCodeAt(path, 1) === COLON &&
        isWin32Separator(charCodeAt(path, 2))
      ) {
        return true;
      }
      return false;
    }

    function parseWin32(path) {
      assertPath(path);

      const result = { root: '', dir: '', base: '', ext: '', name: '' };
      const length = path.length;
      if (length === 0) return result;
      const rootInfo = parseWin32Root(path);
      if (rootInfo.namespacedUncInvalid) {
        throw pathError(
          'PATH_WINDOWS_ROOT',
          'provide a server and share for a namespaced UNC path',
        );
      }

      if (rootInfo.kind === 'rooted' && length === 1) {
        result.root = result.dir = path;
        return result;
      }
      if (
        rootInfo.kind === 'drive' &&
        length === rootInfo.parseRootEnd
      ) {
        result.root = result.dir = path;
        return result;
      }
      if (
        rootInfo.kind === 'namespacedDrive' &&
        length === rootInfo.parseRootEnd
      ) {
        result.root = result.dir = path;
        return result;
      }
      if (
        rootInfo.kind === 'namespacedUnc' &&
        rootInfo.rootOnly
      ) {
        result.root = rootInfo.root;
        result.dir = rootInfo.device;
        return result;
      }
      if (
        rootInfo.kind === 'unc' &&
        rootInfo.rootOnly &&
        rootInfo.parseRootEnd === length
      ) {
        result.root = slice(path, 0, rootInfo.parseRootEnd);
        result.dir = result.root;
        return result;
      }

      const rootEnd = rootInfo.parseRootEnd;
      if (rootEnd > 0) result.root = rootInfo.root;

      let startDot = -1;
      let startPart = rootEnd;
      let end = -1;
      let matchedSlash = true;
      let preDotState = 0;

      for (let i = length - 1; i >= rootEnd; --i) {
        const code = charCodeAt(path, i);
        if (isWin32Separator(code)) {
          if (!matchedSlash) {
            startPart = i + 1;
            break;
          }
          continue;
        }
        if (end === -1) {
          matchedSlash = false;
          end = i + 1;
        }
        if (code === DOT) {
          if (startDot === -1) startDot = i;
          else if (preDotState !== 1) preDotState = 1;
        } else if (startDot !== -1) {
          preDotState = -1;
        }
      }

      if (
        startDot === -1 ||
        end === -1 ||
        preDotState === 0 ||
        (preDotState === 1 && startDot === end - 1 && startDot === startPart + 1)
      ) {
        if (end !== -1) result.base = result.name = slice(path, startPart, end);
      } else {
        result.name = slice(path, startPart, startDot);
        result.base = slice(path, startPart, end);
        result.ext = slice(path, startDot, end);
      }

      if (startPart > 0 && startPart !== rootEnd) {
        result.dir = stripTrailingSeparators(
          slice(path, 0, startPart - 1),
          isWin32Separator,
          rootInfo.kind === 'namespacedUnc' ? rootInfo.rootEnd : rootEnd,
        );
      } else {
        result.dir =
          rootInfo.kind === 'namespacedUnc' ? rootInfo.device : result.root;
      }

      return result;
    }

    function formatWin32(pathObject) {
      return formatPath('\\', pathObject);
    }

    const MAX_COMMON_PATHS = 1 << 20;

    /** Read one length from a possibly proxied array, without coercion. */
    function arrayLength(value, name) {
      if (!isArray(value)) throw new NativeTypeError(name + ' must be an array');
      const length = value.length;
      if (!isSafeInteger(length) || length < 0 || length > 0xffffffff)
        throw new NativeTypeError(name + ' length must be a valid array length');
      if (length > MAX_COMMON_PATHS)
        throw new NativeRangeError(name + ' exceeds the maximum of ' + MAX_COMMON_PATHS + ' entries');
      return length;
    }

    /**
     * Find the shared lexical prefix at component boundaries, without resolving
     * `.` or `..`. This is not a containment check: resolve or normalize first.
     */
    function commonPath(paths, separator) {
      const length = arrayLength(paths, 'paths');
      if (length === 0) return '';
      const first = split(assertPath(paths[0]), separator);
      let end = first.length;
      let append = '';
      for (let j = 1; j < length; ++j) {
        const parts = split(assertPath(paths[j]), separator);
        if (parts.length <= end) {
          end = parts.length;
          append = '';
        }
        for (let i = 0; i < end; ++i) {
          if (first[i] !== parts[i]) {
            end = i;
            append = i === 0 ? '' : separator;
            break;
          }
        }
      }
      return joinArray(sliceArray(first, 0, end), separator) + append;
    }

    function pathError(code, message) {
      const error = new NativeError(message);
      defineProperty(error, 'name', {
        __proto__: null,
        value: 'PathError',
        writable: true,
        enumerable: false,
        configurable: true,
      });
      defineProperty(error, 'code', {
        __proto__: null,
        value: code,
        writable: true,
        enumerable: true,
        configurable: true,
      });
      return error;
    }

    /** Obtain only the process cwd for the host dialect; never translate it. */
    function requireCwd(windows) {
      if (windows !== hostWindows) {
        throw pathError('PATH_CWD_DIALECT', 'provide an absolute base for the non-host path dialect');
      }
      const directory = readCwd();
      if (directory === null) {
        throw pathError('PATH_CWD', 'the working directory is unavailable; provide an absolute base');
      }
      return directory;
    }

    /**
     * A lazy, per-call cwd snapshot for one dialect.
     *
     * `relative` resolves two endpoints; both must see the same directory
     * even if the host directory changes between reads. The first call that
     * actually needs a base reads cwd; later calls in the same operation
     * reuse it. A call whose inputs are all absolute never invokes it.
     */
    function cwdSnapshot(windows) {
      let read = false;
      let value;
      return function readCwdOnce() {
        if (!read) {
          value = requireCwd(windows);
          read = true;
        }
        return value;
      };
    }

    /** Resolve from the rightmost absolute segment, or one cwd snapshot. */
    function resolvePosix(...paths) {
      for (let i = 0; i < paths.length; ++i) assertPath(paths[i]);
      return resolvePosixInternal(paths, cwdSnapshot(false));
    }

    function resolvePosixInternal(paths, readCwdOnce) {
      const tails = newList();
      for (let i = paths.length - 1; i >= -1; --i) {
        const path = i === -1 ? readCwdOnce() : paths[i];
        if (path === '') continue;
        listPush(tails, path);
        if (isPosixSeparator(charCodeAt(path, 0))) break;
      }
      return '/' + normalizedTail(tails, '/', isPosixSeparator);
    }

    function normalizedTail(tails, separator, isSeparator) {
      // Segments were collected right to left. Swap in place before normalizing.
      for (let i = 0, j = tails.length - 1; i < j; ++i, --j) {
        const tail = tails[i];
        tails[i] = tails[j];
        tails[j] = tail;
      }
      return normalizeString(joinArray(tails, separator), false, separator, isSeparator);
    }

    function skipWin32Separators(path, start) {
      while (isWin32Separator(charCodeAt(path, start))) ++start;
      return start;
    }

    function win32ComponentEnd(path, start) {
      while (start < path.length && !isWin32Separator(charCodeAt(path, start))) ++start;
      return start;
    }

    /** A namespace prefix such as `\\?\` or `\\.\`, including slash spellings. */
    function hasNamespacePrefix(path) {
      const marker = charCodeAt(path, 2);
      return isWin32Separator(charCodeAt(path, 0)) && isWin32Separator(charCodeAt(path, 1)) &&
        (marker === 63 || marker === DOT) && isWin32Separator(charCodeAt(path, 3));
    }

    /** Extract a device/share as a unit so `..` cannot climb above it. */
    function resolutionRootWin32(path) {
      const rootInfo = parseWin32Root(path);
      if (rootInfo.namespacedUncInvalid) {
        throw pathError(
          'PATH_WINDOWS_ROOT',
          'provide a server and share for a namespaced UNC path',
        );
      }
      if (rootInfo.kind === 'drive') {
        return {
          device: rootInfo.device,
          drive: rootInfo.drive,
          absolute: rootInfo.absolute,
          end: rootInfo.rootEnd,
        };
      }
      if (rootInfo.kind === 'namespacedDrive') {
        return {
          device: rootInfo.device,
          drive: rootInfo.drive,
          absolute: true,
          end: rootInfo.rootEnd,
        };
      }
      if (rootInfo.kind === 'unc' || rootInfo.kind === 'namespacedUnc') {
        return {
          device: rootInfo.device,
          drive: '',
          absolute: true,
          end: rootInfo.rootEnd,
        };
      }
      if (rootInfo.kind === 'rooted') {
        if (hasNamespacePrefix(path)) {
          throw pathError('PATH_WINDOWS_ROOT', 'provide a complete Windows namespace root');
        }
        return { device: '', drive: '', absolute: true, end: 1 };
      }
      return { device: '', drive: '', absolute: false, end: 0 };
    }

    /** Resolve on one drive/share, without consulting any per-drive environment. */
    function resolveWin32(...paths) {
      for (let i = 0; i < paths.length; ++i) assertPath(paths[i]);
      return resolveWin32Internal(paths, cwdSnapshot(true));
    }

    function resolveWin32Internal(paths, readCwdOnce) {
      let device = '';
      let driveRelative = false;
      let absolute = false;
      const tails = newList();
      for (let i = paths.length - 1; i >= -1; --i) {
        const path = i === -1 ? readCwdOnce() : paths[i];
        if (path === '') continue;
        const root = resolutionRootWin32(path);
        if (root.device !== '') {
          if (device === '') {
            device = root.device;
            driveRelative = !root.absolute;
          } else if (lower(device) !== lower(root.device)) {
            // Windows canonicalization can store a verbatim drive cwd. Match a
            // drive-relative input to this drive, but keep the verbatim spelling.
            if (driveRelative && lower(device) === lower(root.drive)) device = root.device;
            else continue;
          }
        }
        if (!absolute) {
          listPush(tails, slice(path, root.end));
          absolute = root.absolute;
        }
        if (absolute && device !== '') break;
      }
      if (!absolute || device === '') {
        throw pathError('PATH_WINDOWS_ROOT', 'provide an absolute Windows base on the requested drive or share');
      }
      return device + '\\' + normalizedTail(tails, '\\', isWin32Separator);
    }

    /** Compare whole components, retaining the destination's original spelling. */
    function relativeTail(from, to, separator, foldCase) {
      const source = from === '' ? [] : split(from, separator);
      const target = to === '' ? [] : split(to, separator);
      let i = 0;
      while (i < source.length && i < target.length &&
        (foldCase ? lower(source[i]) === lower(target[i]) : source[i] === target[i])) ++i;
      const result = newList();
      for (let j = i; j < source.length; ++j) listPush(result, '..');
      for (; i < target.length; ++i) listPush(result, target[i]);
      const path = joinArray(result, separator);
      // A destination component that starts with a drive letter and colon
      // must not turn this relative result into a drive-relative path.
      return foldCase && (startsWithWin32Drive(path) || hasWin32TrailingColon(path))
        ? '.\\' + path : path;
    }

    function relativePosix(from, to) {
      assertPath(from);
      assertPath(to);
      const readCwdOnce = cwdSnapshot(false);
      const source = resolvePosixInternal([from], readCwdOnce);
      const target = resolvePosixInternal([to], readCwdOnce);
      return relativeTail(slice(source, 1), slice(target, 1), '/', false);
    }

    function relativeWin32(from, to) {
      assertPath(from);
      assertPath(to);
      const readCwdOnce = cwdSnapshot(true);
      const source = resolveWin32Internal([from], readCwdOnce);
      const target = resolveWin32Internal([to], readCwdOnce);
      const sourceRoot = resolutionRootWin32(source);
      const targetRoot = resolutionRootWin32(target);
      if (lower(sourceRoot.device) !== lower(targetRoot.device)) return target;
      return relativeTail(
        slice(source, skipWin32Separators(source, sourceRoot.end)),
        slice(target, skipWin32Separators(target, targetRoot.end)),
        '\\',
        true,
      );
    }

    function toNamespacedPathWin32(path) {
      assertPath(path);
      if (path === '' || hasNamespacePrefix(path)) return path;
      const resolved = resolveWin32(path);
      if (hasNamespacePrefix(resolved)) return resolved;
      if (charCodeAt(resolved, 0) === BACKSLASH) return '\\\\?\\UNC\\' + slice(resolved, 2);
      return '\\\\?\\' + resolved;
    }

    // A fresh genuine RegExp is created on every access. Every RegExp/String
    // method works, while mutating or recompiling one returned instance cannot
    // alter what a later access sees.
    function defineSeparatorPattern(object, source) {
      defineProperty(object, 'SEPARATOR_PATTERN', {
        __proto__: null,
        get: function separatorPattern() {
          return new NativeRegExp(source);
        },
        enumerable: true,
        configurable: false,
      });
      return object;
    }

    const posix = defineSeparatorPattern(
      {
        sep: '/',
        delimiter: ':',
        SEPARATOR: '/',
        DELIMITER: ':',
        join: joinPosix,
        normalize: normalizePosix,
        basename: basenamePosix,
        dirname: dirnamePosix,
        extname: extnamePosix,
        isAbsolute: isAbsolutePosix,
        parse: parsePosix,
        format: formatPosix,
        common: (paths) => commonPath(paths, '/'),
        resolve: resolvePosix,
        relative: relativePosix,
        toNamespacedPath: assertPath,
      },
      '/+',
    );
    freeze(posix);

    const win32 = defineSeparatorPattern(
      {
        sep: '\\',
        delimiter: ';',
        SEPARATOR: '\\',
        DELIMITER: ';',
        join: joinWin32,
        normalize: normalizeWin32,
        basename: basenameWin32,
        dirname: dirnameWin32,
        extname: extnameWin32,
        isAbsolute: isAbsoluteWin32,
        parse: parseWin32,
        format: formatWin32,
        common: (paths) => commonPath(paths, '\\'),
        resolve: resolveWin32,
        relative: relativeWin32,
        toNamespacedPath: toNamespacedPathWin32,
      },
      '[\\\\/]+',
    );
    freeze(win32);

    const native = hostWindows ? win32 : posix;
    const rootObject = {
      posix,
      win32,
      join: native.join,
      normalize: native.normalize,
      basename: native.basename,
      dirname: native.dirname,
      extname: native.extname,
      isAbsolute: native.isAbsolute,
      parse: native.parse,
      format: native.format,
      common: native.common,
      resolve: native.resolve,
      relative: native.relative,
      toNamespacedPath: native.toNamespacedPath,
      SEPARATOR: native.sep,
      DELIMITER: native.delimiter,
      sep: native.sep,
      delimiter: native.delimiter,
    };
    defineSeparatorPattern(rootObject, hostWindows ? '[\\\\/]+' : '/+');
    return freeze(rootObject);
}
