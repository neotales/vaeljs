/**
 * Minimal crypto capability helper mirroring Node's `test/common/crypto`.
 */

export const hasOpenSSL3 = true;

/**
 * Report whether OpenSSL >= (`major`, `minor`) is present (always `false` in VaelJS).
 *
 * @param {number} _major Major version.
 * @param {number} _minor Minor version.
 * @returns {boolean} `false`.
 */
export function hasOpenSSL(_major, _minor) {
    return false;
}
