// codeql[js/useless-expression]
(function createVaelFsAcl(host) {
    "use strict";

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeString = String;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const callBind = Function.prototype.call.bind(Function.prototype.bind);
    const fnCallBind = (fn) => callBind(Function.prototype.call, fn);
    const hasOwn = fnCallBind(Object.prototype.hasOwnProperty);

    const hostCapabilities = host.capabilities;
    const hostGetModeSync = host.getModeSync;
    const hostSetModeSync = host.setModeSync;
    const hostGetAclSync = host.getAclSync;
    const hostSetAclSync = host.setAclSync;
    const hostListXattrsSync = host.listXattrsSync;
    const hostGetXattrSync = host.getXattrSync;
    const hostSetXattrSync = host.setXattrSync;
    const hostRemoveXattrSync = host.removeXattrSync;

    function defineOwn(target, key, value, enumerable = true, writable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = true;
        defineProperty(target, key, desc);
    }

    class AclError extends makeError {
        constructor(code = "VAEL_FS_ACL_IO", message = "") {
            super(message === undefined ? "" : makeString(message));
            defineOwn(this, "name", "AclError", false, true);
            defineOwn(
                this,
                "code",
                code === undefined ? "VAEL_FS_ACL_IO" : makeString(code),
                true,
                false,
            );
        }
    }
    freeze(AclError.prototype);
    freeze(AclError);

    function unwrapResult(res) {
        if (!res || !hasOwn(res, "ok") || !res.ok) {
            const code = res && hasOwn(res, "code") ? res.code : "VAEL_FS_ACL_IO";
            const message = res && hasOwn(res, "message") ? res.message : "";
            throw new AclError(code, message);
        }
        return res.value;
    }

    function capabilities() {
        if (arguments.length !== 0) {
            throw new makeTypeError("capabilities takes no arguments");
        }
        return hostCapabilities();
    }

    function getModeSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("getModeSync takes one or two arguments");
        }
        return unwrapResult(hostGetModeSync(path, options));
    }

    function setModeSync(path, mode, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("setModeSync takes two or three arguments");
        }
        unwrapResult(hostSetModeSync(path, mode, options));
    }

    function getAclSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("getAclSync takes one or two arguments");
        }
        return unwrapResult(hostGetAclSync(path, options));
    }

    function setAclSync(path, entries, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("setAclSync takes two or three arguments");
        }
        unwrapResult(hostSetAclSync(path, entries, options));
    }

    function listXattrsSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("listXattrsSync takes one or two arguments");
        }
        return unwrapResult(hostListXattrsSync(path, options));
    }

    function getXattrSync(path, name, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("getXattrSync takes two or three arguments");
        }
        return unwrapResult(hostGetXattrSync(path, name, options));
    }

    function setXattrSync(path, name, value, options) {
        if (arguments.length < 3 || arguments.length > 4) {
            throw new makeTypeError("setXattrSync takes three or four arguments");
        }
        unwrapResult(hostSetXattrSync(path, name, value, options));
    }

    function removeXattrSync(path, name, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("removeXattrSync takes two or three arguments");
        }
        unwrapResult(hostRemoveXattrSync(path, name, options));
    }

    const mod = objectCreate(null);
    defineOwn(mod, "AclError", AclError, true, false);
    defineOwn(mod, "capabilities", capabilities, true, false);
    defineOwn(mod, "getAclSync", getAclSync, true, false);
    defineOwn(mod, "getModeSync", getModeSync, true, false);
    defineOwn(mod, "getXattrSync", getXattrSync, true, false);
    defineOwn(mod, "listXattrsSync", listXattrsSync, true, false);
    defineOwn(mod, "removeXattrSync", removeXattrSync, true, false);
    defineOwn(mod, "setAclSync", setAclSync, true, false);
    defineOwn(mod, "setModeSync", setModeSync, true, false);
    defineOwn(mod, "setXattrSync", setXattrSync, true, false);
    return freeze(mod);
});
