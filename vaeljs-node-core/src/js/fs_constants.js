// Shared `fs.constants` table builder (NFS-27, NCONST-05).
//
// Included ahead of both `js/fs.js` and `js/constants.js` in every factory
// shape (eager and lazy), so `node:fs`'s own constants and the fs group
// merged into `node:constants` always come from this one table. The values
// are the platform `<fcntl.h>` / `<sys/stat.h>` constants Node publishes
// from libuv (`DefineFsConstants`): Linux/Android values are exact, darwin
// and the BSDs use their XNU/BSD `O_*` encoding, and Windows uses the CRT
// `_O_*` encoding. Keys a platform does not have are omitted, mirroring
// Node's `#ifdef`-guarded table.
//
// SEC-H4/H6: when the host provides target-exact `O_*` values
// (`host.fsOpenConstants()`, from `libc` on Unix / CRT on Windows), they
// override the static table above — the static Linux numbers are wrong
// on Linux aarch64. `O_CLOEXEC` and `O_ACCMODE` are consumed internally
// for flag validation/forwarding and never published (Node does not
// export either).
// The accumulator is null-prototype and every property is installed
// with `defineDataProp`, so a setter planted on `Object.prototype`
// (e.g. `Object.prototype.O_EXCL`) can never intercept a write or hide
// an own key; the returned object carries the normal prototype.
function vaelMakeFsConstants(platform, hostFlags) {
    const out = objectCreate(null);
    const isWin = platform === "win32";
    const isLinux = platform === "linux" || platform === "android";
    const isDarwinLike = platform === "darwin" || platform === "freebsd"
        || platform === "openbsd" || platform === "netbsd" || platform === "dragonfly"
        || platform === "sunos" || platform === "aix";

    out.UV_FS_SYMLINK_DIR = 1;
    out.UV_FS_SYMLINK_JUNCTION = 2;
    out.O_RDONLY = 0;
    out.O_WRONLY = 1;
    out.O_RDWR = 2;
    out.UV_DIRENT_UNKNOWN = 0;
    out.UV_DIRENT_FILE = 1;
    out.UV_DIRENT_DIR = 2;
    out.UV_DIRENT_LINK = 3;
    out.UV_DIRENT_FIFO = 4;
    out.UV_DIRENT_SOCKET = 5;
    out.UV_DIRENT_CHAR = 6;
    out.UV_DIRENT_BLOCK = 7;
    out.S_IFMT = 61440;
    out.S_IFREG = 32768;
    out.S_IFDIR = 16384;
    out.S_IFCHR = 8192;
    out.S_IFBLK = 24576;
    out.S_IFIFO = 4096;
    out.S_IFLNK = 40960;
    out.S_IFSOCK = 49152;
    if (isWin) {
        out.O_CREAT = 256;
        out.O_EXCL = 1024;
    } else if (isDarwinLike && !isLinux) {
        out.O_CREAT = 512;
        out.O_EXCL = 2048;
    } else {
        out.O_CREAT = 64;
        out.O_EXCL = 128;
    }
    out.UV_FS_O_FILEMAP = 0;
    out.UV_FS_O_TEMPORARY = 0;
    out.UV_FS_O_SHORT_LIVED = 0;
    out.UV_FS_O_SEQUENTIAL = 0;
    out.UV_FS_O_RANDOM = 0;
    if (!isWin) {
        out.O_NOCTTY = isLinux ? 256 : 131072;
    }
    out.O_TRUNC = isWin ? 512 : (isLinux ? 512 : 1024);
    out.O_APPEND = isWin || isDarwinLike ? 8 : 1024;
    if (isLinux) {
        out.O_DIRECTORY = 65536;
        out.O_NOATIME = 262144;
        out.O_NOFOLLOW = 131072;
        out.O_SYNC = 1052672;
        out.O_DSYNC = 4096;
        out.O_DIRECT = 16384;
        out.O_NONBLOCK = 2048;
    } else if (isDarwinLike) {
        out.O_DIRECTORY = 1048576;
        out.O_NOFOLLOW = 256;
        out.O_SYNC = 128;
        out.O_DSYNC = 8388608;
        out.O_NONBLOCK = 4;
        if (platform === "darwin") out.O_SYMLINK = 2097152;
    }
    out.S_IRWXU = 448;
    out.S_IRUSR = 256;
    out.S_IWUSR = 128;
    out.S_IXUSR = 64;
    out.S_IRWXG = 56;
    out.S_IRGRP = 32;
    out.S_IWGRP = 16;
    out.S_IXGRP = 8;
    out.S_IRWXO = 7;
    out.S_IROTH = 4;
    out.S_IWOTH = 2;
    out.S_IXOTH = 1;
    out.F_OK = 0;
    out.R_OK = 4;
    out.W_OK = 2;
    out.X_OK = 1;
    out.UV_FS_COPYFILE_EXCL = 1;
    out.COPYFILE_EXCL = 1;
    out.UV_FS_COPYFILE_FICLONE = 2;
    out.COPYFILE_FICLONE = 2;
    out.UV_FS_COPYFILE_FICLONE_FORCE = 4;
    out.COPYFILE_FICLONE_FORCE = 4;

    // Target-exact host `O_*` values win over the static table (SEC-H4).
    if (hostFlags !== null && hostFlags !== undefined && typeof hostFlags === "object") {
        const flagKeys = objectKeys(hostFlags);
        for (let i = 0; i < flagKeys.length; i++) {
            const key = flagKeys[i];
            if (key === "O_CLOEXEC" || key === "O_ACCMODE") continue;
            const desc = getOwnPropertyDescriptor(hostFlags, key);
            const value = desc !== undefined && "value" in desc ? desc.value : hostFlags[key];
            if (typeof value === "number") defineDataProp(out, key, value);
        }
    }

    const res = {};
    const outKeys = objectKeys(out);
    for (let i = 0; i < outKeys.length; i++) {
        const key = outKeys[i];
        defineDataProp(res, key, out[key]);
    }
    return res;
}
