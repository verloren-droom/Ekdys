"use strict";
function validRequest(request) {
    return request !== null && typeof request === "object" && request.action === "record" &&
        typeof request.source === "string" && /^subject:[a-z0-9][a-z0-9.-]{0,55}$/.test(request.source);
}
globalThis.handle = (input) => {
    if (input.publishVersion === 1) {
        const request = input.request;
        if (!validRequest(request)) throw new Error("invalid_publication_action");
        const event = JSON.parse(request.value);
        if (event === null || typeof event !== "object" || Array.isArray(event) ||
            Object.keys(event).length !== 2 || !Object.hasOwn(event, "payload") ||
            typeof event.topic !== "string" || !/^[a-z][a-z0-9-]{0,31}$/.test(event.topic))
            throw new Error("invalid_publication_action");
        return { publishVersion: 1, topic: event.topic, payload: event.payload };
    }
    if (input.dataVersion === 1) {
        const request = input.request;
        if (!validRequest(request)) throw new Error("invalid_storage_action");
        const operation = JSON.parse(request.value);
        const fields = operation !== null && typeof operation === "object" && !Array.isArray(operation)
            ? Object.keys(operation) : [];
        if (operation?.operation === "read" && fields.length === 1) {
            return { dataVersion: 1, operation: "read", record: request.source };
        }
        if (operation?.operation === "read_range" && fields.length === 4 &&
            Object.hasOwn(operation, "expected") && Object.hasOwn(operation, "offset") &&
            Object.hasOwn(operation, "length")) {
            return {
                dataVersion: 1, operation: "read_range", record: request.source,
                expected: operation.expected, offset: operation.offset, length: operation.length,
            };
        }
        if (operation?.operation === "write" && fields.length === 3 &&
            Object.hasOwn(operation, "expected") && Object.hasOwn(operation, "value") &&
            (operation.expected === null || typeof operation.expected === "string") &&
            typeof operation.value === "string") {
            return {
                dataVersion: 1, operation: "write", record: request.source,
                expected: operation.expected, value: operation.value,
            };
        }
        if (operation?.operation === "write_upload" && fields.length === 3 &&
            Object.hasOwn(operation, "expected") && Object.hasOwn(operation, "totalBytes") &&
            (operation.expected === null || typeof operation.expected === "string") &&
            Number.isSafeInteger(operation.totalBytes) && operation.totalBytes >= 0 &&
            operation.totalBytes <= 65536) {
            return {
                dataVersion: 1, operation: "write_upload", record: request.source,
                expected: operation.expected, totalBytes: operation.totalBytes,
            };
        }
        throw new Error("invalid_storage_action");
    }
    if (input.eventVersion !== 1 || input.event !== null || input.state !== null)
        throw new Error("invalid_storage_reference_input");
    return {
        eventVersion: 1,
        state: null,
        view: {
            inputBinding: "view", text: "Encrypted records",
            input: { id: "record", label: "Record operation", maxBytes: 512 }, items: [],
        },
        events: [],
    };
};
