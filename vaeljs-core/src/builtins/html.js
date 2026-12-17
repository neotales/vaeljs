// The `vael:html` built-in module factory, evaluated inside `vael.js` only when
// the `vael-html` Cargo feature is enabled.
function createVaelHtml(deps) {
    "use strict";

    const ops = deps.ops;
    const opParse = ops.op_vael_html_parse;
    const opParseFragment = ops.op_vael_html_parse_fragment;
    const opDocDispose = ops.op_vael_html_doc_dispose;
    const opDocIsDisposed = ops.op_vael_html_doc_is_disposed;
    const opDocTitle = ops.op_vael_html_doc_title;
    const opDocHead = ops.op_vael_html_doc_head;
    const opDocBody = ops.op_vael_html_doc_body;
    const opDocDocumentElement = ops.op_vael_html_doc_document_element;
    const opDocBaseUri = ops.op_vael_html_doc_base_uri;
    const opDocOuterHtml = ops.op_vael_html_doc_outer_html;
    const opDocTextContent = ops.op_vael_html_doc_text_content;
    const opDocQuerySelector = ops.op_vael_html_doc_query_selector;
    const opDocQuerySelectorAll = ops.op_vael_html_doc_query_selector_all;
    const opDocGetElementById = ops.op_vael_html_doc_get_element_by_id;
    const opDocGetElementsByTagName = ops.op_vael_html_doc_get_elements_by_tag_name;
    const opDocGetElementsByClassName = ops.op_vael_html_doc_get_elements_by_class_name;

    const opElTagName = ops.op_vael_html_el_tag_name;
    const opElLocalName = ops.op_vael_html_el_local_name;
    const opElId = ops.op_vael_html_el_id;
    const opElSetId = ops.op_vael_html_el_set_id;
    const opElClassName = ops.op_vael_html_el_class_name;
    const opElSetClassName = ops.op_vael_html_el_set_class_name;
    const opElDataset = ops.op_vael_html_el_dataset;
    const opElTextContent = ops.op_vael_html_el_text_content;
    const opElOwnText = ops.op_vael_html_el_own_text;
    const opElInnerHtml = ops.op_vael_html_el_inner_html;
    const opElOuterHtml = ops.op_vael_html_el_outer_html;
    const opElParentElement = ops.op_vael_html_el_parent_element;
    const opElChildren = ops.op_vael_html_el_children;
    const opElFirstElementChild = ops.op_vael_html_el_first_element_child;
    const opElLastElementChild = ops.op_vael_html_el_last_element_child;
    const opElNextElementSibling = ops.op_vael_html_el_next_element_sibling;
    const opElPreviousElementSibling = ops.op_vael_html_el_previous_element_sibling;
    const opElGetAttribute = ops.op_vael_html_el_get_attribute;
    const opElSetAttribute = ops.op_vael_html_el_set_attribute;
    const opElRemoveAttribute = ops.op_vael_html_el_remove_attribute;
    const opElHasAttribute = ops.op_vael_html_el_has_attribute;
    const opElGetAttributeNames = ops.op_vael_html_el_get_attribute_names;
    const opElResolveUrl = ops.op_vael_html_el_resolve_url;
    const opElQuerySelector = ops.op_vael_html_el_query_selector;
    const opElQuerySelectorAll = ops.op_vael_html_el_query_selector_all;
    const opElGetElementsByTagName = ops.op_vael_html_el_get_elements_by_tag_name;
    const opElGetElementsByClassName = ops.op_vael_html_el_get_elements_by_class_name;
    const opElClosest = ops.op_vael_html_el_closest;
    const opElMatches = ops.op_vael_html_el_matches;
    const opElRemove = ops.op_vael_html_el_remove;
    const opElReplaceWith = ops.op_vael_html_el_replace_with;
    const opElAppend = ops.op_vael_html_el_append;
    const opElPrepend = ops.op_vael_html_el_prepend;
    const opElAppendText = ops.op_vael_html_el_append_text;
    const opElPrependText = ops.op_vael_html_el_prepend_text;
    const opElSetTextContent = ops.op_vael_html_el_set_text_content;
    const opElResolveSafeUrl = ops.op_vael_html_el_resolve_safe_url;

    const opClassList = ops.op_vael_html_class_list;
    const opClassListContains = ops.op_vael_html_class_list_contains;
    const opClassListAdd = ops.op_vael_html_class_list_add;
    const opClassListRemove = ops.op_vael_html_class_list_remove;
    const opClassListToggle = ops.op_vael_html_class_list_toggle;
    const opClassListReplace = ops.op_vael_html_class_list_replace;

    const primordials = deps.primordials;
    const makeError = deps.Error;
    const makeTypeError = deps.TypeError;
    const makeRangeError = deps.RangeError;
    const makeString = deps.String;
    const NativeSymbol = deps.Symbol;
    const NativeFinalizationRegistry = deps.FinalizationRegistry;
    const freeze = primordials.objectFreeze;
    const defineProperty = primordials.objectDefineProperty;
    const objectCreate = primordials.objectCreate;
    const arrayJoin = primordials.arrayJoin;
    const arrayValues = primordials.arrayValues;
    const numberIsInteger = primordials.numberIsInteger;
    const disposeSymbol = typeof NativeSymbol.dispose === "symbol" ? NativeSymbol.dispose : null;
    const iteratorSymbol = NativeSymbol.iterator;
    const docToken = NativeSymbol("vaeljs.html.HtmlDocument");
    const elemToken = NativeSymbol("vaeljs.html.HtmlElement");
    const classListToken = NativeSymbol("vaeljs.html.ClassList");

    const finalizationRegister = primordials.finalizationRegister;
    const finalizationUnregister = primordials.finalizationUnregister;
    const docRegistry = typeof NativeFinalizationRegistry === "function"
        ? new NativeFinalizationRegistry((docId) => {
            try {
                opDocDispose(docId);
            } catch {}
        })
        : null;

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    function freezeNullMod(entries) {
        const mod = objectCreate(null);
        for (let i = 0; i < entries.length; i += 1) {
            const pair = entries[i];
            defineOwn(mod, pair[0], pair[1], true, false);
        }
        return freeze(mod);
    }

    /**
     * Typed error thrown by `vael:html` parsing, selector, and DOM operations,
     * carrying a stable `VAEL_HTML_*` error code.
     */
    function isHtmlErrorCode(code) {
        switch (code) {
            case "VAEL_HTML_DISPOSED":
            case "VAEL_HTML_INVALID_DOCUMENT":
            case "VAEL_HTML_INVALID_NODE":
            case "VAEL_HTML_INVALID_SELECTOR":
            case "VAEL_HTML_INVALID_URL":
            case "VAEL_HTML_INVALID_OPTION":
            case "VAEL_HTML_INVALID_ATTRIBUTE":
            case "VAEL_HTML_TOO_LARGE":
            case "VAEL_HTML_TOO_MANY_DOCUMENTS":
            case "VAEL_HTML_LIMIT_EXCEEDED":
                return true;
            default:
                return false;
        }
    }
    class HtmlError extends makeError {
        constructor(code, message) {
            if (typeof code !== "string" || !isHtmlErrorCode(code)) {
                throw new makeTypeError("HtmlError code must be a valid VAEL_HTML_* code");
            }
            const msg = message === undefined
                ? ""
                : typeof message === "string"
                    ? message
                    : makeString(message);
            super(msg);
            defineOwn(this, "name", "HtmlError", false, true);
            defineOwn(this, "code", code, true, false);
        }
    }
    freeze(HtmlError.prototype);
    freeze(HtmlError);

    function throwOutcome(outcome) {
        if (outcome.name === "HtmlError") {
            throw new HtmlError(outcome.code, outcome.message);
        }
        if (outcome.name === "RangeError") {
            throw new makeRangeError(outcome.message);
        }
        throw new makeTypeError(outcome.message);
    }

    function unwrapValue(outcome) {
        if (!outcome.ok) {
            throwOutcome(outcome);
        }
        return outcome.value;
    }

    function unwrapUnit(outcome) {
        if (!outcome.ok) {
            throwOutcome(outcome);
        }
    }

    function wrapElement(docId, nodeId) {
        return nodeId === null ? null : new HtmlElement(docId, nodeId, elemToken);
    }

    function wrapElements(docId, nodeIds) {
        const out = [];
        for (let i = 0; i < nodeIds.length; i += 1) {
            defineOwn(out, out.length, new HtmlElement(docId, nodeIds[i], elemToken), true, true);
        }
        return out;
    }

    /**
     * Live token-list view over an element's `class` attribute.
     */
    class ClassList {
        #docId;
        #nodeId;

        constructor(...args) {
            if (args.length !== 3 || args[2] !== classListToken) {
                throw new makeTypeError("ClassList cannot be constructed directly");
            }
            this.#docId = args[0];
            this.#nodeId = args[1];
            freeze(this);
        }

        get length() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return unwrapValue(opClassList(this.#docId, this.#nodeId)).length;
        }

        get value() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return arrayJoin(unwrapValue(opClassList(this.#docId, this.#nodeId)), " ");
        }

        contains(token) {
            if (arguments.length !== 1) {
                throw new makeTypeError("contains takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return unwrapValue(opClassListContains(this.#docId, this.#nodeId, token));
        }

        add(...tokens) {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            if (opDocIsDisposed(this.#docId)) {
                throw new HtmlError("VAEL_HTML_DISPOSED", "HTML document has been disposed");
            }
            unwrapUnit(opClassListAdd(this.#docId, this.#nodeId, tokens));
        }

        remove(...tokens) {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            if (opDocIsDisposed(this.#docId)) {
                throw new HtmlError("VAEL_HTML_DISPOSED", "HTML document has been disposed");
            }
            unwrapUnit(opClassListRemove(this.#docId, this.#nodeId, tokens));
        }

        toggle(token, force = undefined) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("toggle takes 1 or 2 arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return unwrapValue(opClassListToggle(this.#docId, this.#nodeId, token, force));
        }

        replace(oldToken, newToken) {
            if (arguments.length !== 2) {
                throw new makeTypeError("replace takes 2 arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return unwrapValue(opClassListReplace(this.#docId, this.#nodeId, oldToken, newToken));
        }

        item(index) {
            if (arguments.length !== 1) {
                throw new makeTypeError("item takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            if (opDocIsDisposed(this.#docId)) {
                throw new HtmlError("VAEL_HTML_DISPOSED", "HTML document has been disposed");
            }
            if (typeof index !== "number") {
                throw new makeTypeError("index must be a number");
            }
            const list = unwrapValue(opClassList(this.#docId, this.#nodeId));
            if (!numberIsInteger(index) || index < 0 || index >= list.length) {
                return null;
            }
            return list[index];
        }

        toArray() {
            if (arguments.length !== 0) {
                throw new makeTypeError("toArray takes no arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return unwrapValue(opClassList(this.#docId, this.#nodeId));
        }

        toString() {
            if (arguments.length !== 0) {
                throw new makeTypeError("toString takes no arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return arrayJoin(unwrapValue(opClassList(this.#docId, this.#nodeId)), " ");
        }

        [iteratorSymbol]() {
            if (arguments.length !== 0) {
                throw new makeTypeError("ClassList[Symbol.iterator] takes no arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid ClassList receiver");
            }
            return arrayValues(unwrapValue(opClassList(this.#docId, this.#nodeId)));
        }
    }
    freeze(ClassList.prototype);
    freeze(ClassList);

    /**
     * Element handle belonging to an open `HtmlDocument`.
     */
    class HtmlElement {
        #docId;
        #nodeId;

        constructor(...args) {
            if (args.length !== 3 || args[2] !== elemToken) {
                throw new makeTypeError("HtmlElement cannot be constructed directly");
            }
            this.#docId = args[0];
            this.#nodeId = args[1];
            freeze(this);
        }

        get tagName() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElTagName(this.#docId, this.#nodeId));
        }

        get localName() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElLocalName(this.#docId, this.#nodeId));
        }

        get id() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElId(this.#docId, this.#nodeId));
        }

        set id(value) {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElSetId(this.#docId, this.#nodeId, value));
        }

        get className() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElClassName(this.#docId, this.#nodeId));
        }

        set className(value) {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElSetClassName(this.#docId, this.#nodeId, value));
        }

        get classList() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            if (opDocIsDisposed(this.#docId)) {
                throw new HtmlError("VAEL_HTML_DISPOSED", "HTML document has been disposed");
            }
            return new ClassList(this.#docId, this.#nodeId, classListToken);
        }

        get dataset() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            const pairs = unwrapValue(opElDataset(this.#docId, this.#nodeId));
            const out = {};
            for (let i = 0; i < pairs.length; i += 2) {
                defineOwn(out, pairs[i], pairs[i + 1], true, false);
            }
            return freeze(out);
        }

        get textContent() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElTextContent(this.#docId, this.#nodeId));
        }

        get ownText() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElOwnText(this.#docId, this.#nodeId));
        }

        get innerHTML() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElInnerHtml(this.#docId, this.#nodeId));
        }

        get outerHTML() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElOuterHtml(this.#docId, this.#nodeId));
        }

        get parentElement() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElement(this.#docId, unwrapValue(opElParentElement(this.#docId, this.#nodeId)));
        }

        get children() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElements(this.#docId, unwrapValue(opElChildren(this.#docId, this.#nodeId)));
        }

        get firstElementChild() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElement(
                this.#docId,
                unwrapValue(opElFirstElementChild(this.#docId, this.#nodeId)),
            );
        }

        get lastElementChild() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElement(
                this.#docId,
                unwrapValue(opElLastElementChild(this.#docId, this.#nodeId)),
            );
        }

        get nextElementSibling() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElement(
                this.#docId,
                unwrapValue(opElNextElementSibling(this.#docId, this.#nodeId)),
            );
        }

        get previousElementSibling() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElement(
                this.#docId,
                unwrapValue(opElPreviousElementSibling(this.#docId, this.#nodeId)),
            );
        }

        getAttribute(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("getAttribute takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElGetAttribute(this.#docId, this.#nodeId, name));
        }

        setAttribute(name, value) {
            if (arguments.length !== 2) {
                throw new makeTypeError("setAttribute takes 2 arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElSetAttribute(this.#docId, this.#nodeId, name, value));
        }

        removeAttribute(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("removeAttribute takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElRemoveAttribute(this.#docId, this.#nodeId, name));
        }

        hasAttribute(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("hasAttribute takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElHasAttribute(this.#docId, this.#nodeId, name));
        }

        getAttributeNames() {
            if (arguments.length !== 0) {
                throw new makeTypeError("getAttributeNames takes no arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElGetAttributeNames(this.#docId, this.#nodeId));
        }

        resolveUrl(attr = undefined) {
            if (arguments.length > 1) {
                throw new makeTypeError("resolveUrl takes at most 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElResolveUrl(this.#docId, this.#nodeId, attr));
        }

        querySelector(selector) {
            if (arguments.length !== 1) {
                throw new makeTypeError("querySelector takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElement(
                this.#docId,
                unwrapValue(opElQuerySelector(this.#docId, this.#nodeId, selector)),
            );
        }

        querySelectorAll(selector) {
            if (arguments.length !== 1) {
                throw new makeTypeError("querySelectorAll takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElements(
                this.#docId,
                unwrapValue(opElQuerySelectorAll(this.#docId, this.#nodeId, selector)),
            );
        }

        getElementsByTagName(tagName) {
            if (arguments.length !== 1) {
                throw new makeTypeError("getElementsByTagName takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElements(
                this.#docId,
                unwrapValue(opElGetElementsByTagName(this.#docId, this.#nodeId, tagName)),
            );
        }

        getElementsByClassName(classNames) {
            if (arguments.length !== 1) {
                throw new makeTypeError("getElementsByClassName takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElements(
                this.#docId,
                unwrapValue(opElGetElementsByClassName(this.#docId, this.#nodeId, classNames)),
            );
        }

        closest(selector) {
            if (arguments.length !== 1) {
                throw new makeTypeError("closest takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return wrapElement(
                this.#docId,
                unwrapValue(opElClosest(this.#docId, this.#nodeId, selector)),
            );
        }

        matches(selector) {
            if (arguments.length !== 1) {
                throw new makeTypeError("matches takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElMatches(this.#docId, this.#nodeId, selector));
        }

        isSameNode(other) {
            if (arguments.length !== 1) {
                throw new makeTypeError("isSameNode takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            if (opDocIsDisposed(this.#docId)) {
                throw new HtmlError("VAEL_HTML_DISPOSED", "HTML document has been disposed");
            }
            if (other === null || (typeof other !== "object" && typeof other !== "function")) {
                return false;
            }
            try {
                return #docId in other &&
                    this.#docId === other.#docId &&
                    this.#nodeId === other.#nodeId;
            } catch {
                return false;
            }
        }

        remove() {
            if (arguments.length !== 0) {
                throw new makeTypeError("remove takes no arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElRemove(this.#docId, this.#nodeId));
        }

        replaceWith(html) {
            if (arguments.length !== 1) {
                throw new makeTypeError("replaceWith takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElReplaceWith(this.#docId, this.#nodeId, html));
        }

        append(html) {
            if (arguments.length !== 1) {
                throw new makeTypeError("append takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElAppend(this.#docId, this.#nodeId, html));
        }

        prepend(html) {
            if (arguments.length !== 1) {
                throw new makeTypeError("prepend takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElPrepend(this.#docId, this.#nodeId, html));
        }

        appendText(text) {
            if (arguments.length !== 1) {
                throw new makeTypeError("appendText takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElAppendText(this.#docId, this.#nodeId, text));
        }

        prependText(text) {
            if (arguments.length !== 1) {
                throw new makeTypeError("prependText takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElPrependText(this.#docId, this.#nodeId, text));
        }

        setTextContent(text) {
            if (arguments.length !== 1) {
                throw new makeTypeError("setTextContent takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            unwrapUnit(opElSetTextContent(this.#docId, this.#nodeId, text));
        }

        resolveSafeUrl(attr) {
            if (arguments.length > 1) {
                throw new makeTypeError("resolveSafeUrl takes at most 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlElement receiver");
            }
            return unwrapValue(opElResolveSafeUrl(this.#docId, this.#nodeId, attr));
        }
    }
    freeze(HtmlElement.prototype);
    freeze(HtmlElement);

    /**
     * Parsed HTML5 DOM tree or fragment backed by an engine-managed native DOM
     * store.
     */
    class HtmlDocument {
        #docId;
        #disposed = false;
        #gcToken;

        constructor(...args) {
            if (args.length !== 2 || args[1] !== docToken) {
                throw new makeTypeError("HtmlDocument cannot be constructed directly");
            }
            const docId = args[0];
            this.#docId = docId;
            this.#gcToken = objectCreate(null);
            if (docRegistry !== null && typeof finalizationRegister === "function") {
                finalizationRegister(docRegistry, this, docId, this.#gcToken);
            }
            freeze(this);
        }

        get title() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return unwrapValue(opDocTitle(this.#docId));
        }

        get head() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElement(this.#docId, unwrapValue(opDocHead(this.#docId)));
        }

        get body() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElement(this.#docId, unwrapValue(opDocBody(this.#docId)));
        }

        get documentElement() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElement(this.#docId, unwrapValue(opDocDocumentElement(this.#docId)));
        }

        get baseURI() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return unwrapValue(opDocBaseUri(this.#docId));
        }

        get outerHTML() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return unwrapValue(opDocOuterHtml(this.#docId));
        }

        get textContent() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return unwrapValue(opDocTextContent(this.#docId));
        }

        get disposed() {
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return this.#disposed || opDocIsDisposed(this.#docId);
        }

        querySelector(selector) {
            if (arguments.length !== 1) {
                throw new makeTypeError("querySelector takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElement(this.#docId, unwrapValue(opDocQuerySelector(this.#docId, selector)));
        }

        querySelectorAll(selector) {
            if (arguments.length !== 1) {
                throw new makeTypeError("querySelectorAll takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElements(
                this.#docId,
                unwrapValue(opDocQuerySelectorAll(this.#docId, selector)),
            );
        }

        getElementById(id) {
            if (arguments.length !== 1) {
                throw new makeTypeError("getElementById takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElement(this.#docId, unwrapValue(opDocGetElementById(this.#docId, id)));
        }

        getElementsByTagName(tagName) {
            if (arguments.length !== 1) {
                throw new makeTypeError("getElementsByTagName takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElements(
                this.#docId,
                unwrapValue(opDocGetElementsByTagName(this.#docId, tagName)),
            );
        }

        getElementsByClassName(classNames) {
            if (arguments.length !== 1) {
                throw new makeTypeError("getElementsByClassName takes 1 argument");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            return wrapElements(
                this.#docId,
                unwrapValue(opDocGetElementsByClassName(this.#docId, classNames)),
            );
        }

        dispose() {
            if (arguments.length !== 0) {
                throw new makeTypeError("dispose takes no arguments");
            }
            if (!(#docId in this)) {
                throw new makeTypeError("Invalid HtmlDocument receiver");
            }
            if (this.#disposed) {
                return;
            }
            this.#disposed = true;
            if (docRegistry !== null && typeof finalizationUnregister === "function") {
                finalizationUnregister(docRegistry, this.#gcToken);
            }
            opDocDispose(this.#docId);
        }
    }
    if (disposeSymbol !== null) {
        defineProperty(HtmlDocument.prototype, disposeSymbol, {
            __proto__: null,
            value: HtmlDocument.prototype.dispose,
            writable: false,
            enumerable: false,
            configurable: false,
        });
    }
    freeze(HtmlDocument.prototype);
    freeze(HtmlDocument);

    function parse(html, options = undefined) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("parse takes 1 or 2 arguments");
        }
        return new HtmlDocument(unwrapValue(opParse(html, options)), docToken);
    }

    function parseFragment(html, options = undefined) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("parseFragment takes 1 or 2 arguments");
        }
        return new HtmlDocument(unwrapValue(opParseFragment(html, options)), docToken);
    }

    return freezeNullMod([
        ["parse", parse],
        ["parseFragment", parseFragment],
        ["HtmlDocument", HtmlDocument],
        ["HtmlElement", HtmlElement],
        ["ClassList", ClassList],
        ["HtmlError", HtmlError],
    ]);
}
