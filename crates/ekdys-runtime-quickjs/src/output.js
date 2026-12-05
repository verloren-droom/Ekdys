"use strict";

// Run before plugin source, and keep these references inside the VM closure.
(() => {
    const numberValueOf = Number.prototype.valueOf;
    const typeErrorPrototype = TypeError.prototype;
    const apply = Reflect.apply;
    const getPrototypeOf = Object.getPrototypeOf;
    const isError = Error.isError;
    const noArguments = [];

    // The native brand check throws for ordinary objects. QuickJS builds an
    // error stack before catch, so plugin-controlled stack hooks must never run
    // during this check. Set the engine slots before sealing their accessors.
    Error.stackTraceLimit = 0;
    Error.prepareStackTrace = undefined;
    Object.defineProperties(Error, {
        stackTraceLimit: {value: 0, writable: false, configurable: false},
        prepareStackTrace: {value: undefined, writable: false, configurable: false}
    });

    return validate => (key, value) => {
        if (value !== null && typeof value === "object") {
            let isNumber = false;
            try {
                apply(numberValueOf, value, noArguments);
                isNumber = true;
            } catch (error) {
                // Only the native Number brand rejection is expected. Other
                // failures propagate; VM interrupts bypass this catch entirely.
                if (!isError(error) || getPrototypeOf(error) !== typeErrorPrototype)
                    throw error;
            }
            // Match stringify's actual ToNumber once, including custom
            // Symbol.toPrimitive/valueOf. Returning its primitive prevents a
            // second conversion after validation. Keep user code outside catch.
            if (isNumber) value = +value;
        }
        // Count in Rust during this same traversal, before later getters run.
        // UTF-16 length bounds string UTF-8 from below; exact bytes still follow.
        validate(value, typeof value === "string" ? value.length + 2 : 0);
        return value;
    };
})()
