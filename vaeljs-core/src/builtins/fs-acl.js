// The `vael:fs/acl` built-in module factory, evaluated inside `vael.js`.
// codeql[js/useless-expression]
(function createVaelFsAcl(deps) {
    "use strict";

    const ops = deps.ops;
    const opCapabilities = ops.op_vael_fs_acl_capabilities;
    const opGetMode = ops.op_vael_fs_acl_get_mode;
    const opSetMode = ops.op_vael_fs_acl_set_mode;
    const opGetAcl = ops.op_vael_fs_acl_get_acl;
    const opSetAcl = ops.op_vael_fs_acl_set_acl;
    const opListXattrs = ops.op_vael_fs_acl_list_xattrs;
    const opGetXattr = ops.op_vael_fs_acl_get_xattr;
    const opSetXattr = ops.op_vael_fs_acl_set_xattr;
    const opRemoveXattr = ops.op_vael_fs_acl_remove_xattr;

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    /**
     * Error thrown by `vael:fs/acl` operations for missing targets,
     * permission denials, invalid arguments, unsupported schemes/platforms,
     * refused symlinks, size/count limits, or I/O failures.
     */
    class AclError extends makeError {
        constructor(code, message) {
            super(message);
            defineOwn(this, "name", "AclError", false, true);
            defineOwn(this, "code", code, true, false);
        }
    }
    freeze(AclError.prototype);
    freeze(AclError);

    function throwAcl(outcome) {
        if (outcome.name === "TypeError") {
            throw new makeTypeError(outcome.message);
        }
        if (outcome.name === "RangeError") {
            throw new makeRangeError(outcome.message);
        }
        throw new AclError(outcome.code, outcome.message);
    }

    function unwrapAcl(outcome) {
        if (!outcome.ok) throwAcl(outcome);
        return outcome.value;
    }

    function unwrapAclUnit(outcome) {
        if (!outcome.ok) throwAcl(outcome);
    }

    function capabilities() {
        if (arguments.length !== 0) {
            throw new makeTypeError("capabilities takes no arguments");
        }
        return opCapabilities();
    }

    function getModeSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("getModeSync takes one or two arguments");
        }
        return unwrapAcl(opGetMode(path, options));
    }

    function setModeSync(path, mode, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("setModeSync takes two or three arguments");
        }
        unwrapAclUnit(opSetMode(path, mode, options));
    }

    function getAclSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("getAclSync takes one or two arguments");
        }
        return unwrapAcl(opGetAcl(path, options));
    }

    function setAclSync(path, entries, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("setAclSync takes two or three arguments");
        }
        unwrapAclUnit(opSetAcl(path, entries, options));
    }

    function listXattrsSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("listXattrsSync takes one or two arguments");
        }
        return unwrapAcl(opListXattrs(path, options));
    }

    function getXattrSync(path, name, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("getXattrSync takes two or three arguments");
        }
        return unwrapAcl(opGetXattr(path, name, options));
    }

    function setXattrSync(path, name, value, options) {
        if (arguments.length < 3 || arguments.length > 4) {
            throw new makeTypeError("setXattrSync takes three or four arguments");
        }
        unwrapAclUnit(opSetXattr(path, name, value, options));
    }

    function removeXattrSync(path, name, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("removeXattrSync takes two or three arguments");
        }
        unwrapAclUnit(opRemoveXattr(path, name, options));
    }

    return freeze({
        AclError,
        capabilities,
        getAclSync,
        getModeSync,
        getXattrSync,
        listXattrsSync,
        removeXattrSync,
        setAclSync,
        setModeSync,
        setXattrSync,
    });
})
