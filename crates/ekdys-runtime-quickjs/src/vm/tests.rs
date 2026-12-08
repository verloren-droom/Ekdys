use super::*;
use std::time::Duration;

fn evaluate(source: &str, input: &str, limits: Limits) -> Result<String, RuntimeError> {
    ekdys_runtime::evaluate(super::evaluate, source, input, limits)
}
fn evaluate_validated(
    source: &str,
    input: JsonTextRef<'_>,
    limits: Limits,
) -> Result<JsonText, RuntimeError> {
    super::evaluate(Invocation::new(source, input, limits)?)
}
fn evaluate_peer(
    source: &str,
    input: JsonTextRef<'_>,
    limits: Limits,
    exchange: impl FnOnce(&str) -> Result<String, &'static str> + 'static,
) -> Result<JsonText, RuntimeError> {
    let mut call = Invocation::new(source, input, limits)?;
    call.exchange = Some(Box::new(exchange));
    super::evaluate(call)
}

fn limits() -> Limits {
    Limits {
        memory_bytes: 8 * 1024 * 1024,
        stack_bytes: 256 * 1024,
        timeout: Duration::from_millis(100),
        max_source_bytes: 32 * 1024,
        max_input_bytes: 32 * 1024,
        max_output_bytes: 32 * 1024,
    }
}

#[test]
fn isolated_async_continuation_has_one_bridge_and_keeps_active_budget() {
    let input = JsonTextRef::new("7").unwrap();
    let output = evaluate_peer(
        r#"globalThis.handle = async (x, exchange) => {
            const result = await Promise.resolve(exchange(JSON.stringify({value:x})));
            return {value:JSON.parse(result).value+1, network:typeof fetch, bridge:typeof exchangePeer};
        };"#,
        input, limits(), |request| {
            assert_eq!(request, r#"{"value":7}"#);
            // Parent waiting is outside VM-active computation, but the
            // executor remains responsible for the absolute wall deadline.
            std::thread::sleep(Duration::from_millis(120));
            Ok(request.to_owned())
        },
    ).unwrap();
    assert_eq!(
        &*output,
        r#"{"value":8,"network":"undefined","bridge":"undefined"}"#
    );
    for source in [
        "globalThis.handle=async(x,exchange)=>{exchange('null');return exchange('null')}",
        "globalThis.handle=async(x,exchange)=>{exchange('null');while(true){}}",
        "globalThis.handle=async()=>new Promise(()=>{})",
        "globalThis.handle=async(x,exchange)=>exchange('{broken')",
    ] {
        assert!(evaluate_peer(source, input, limits(), |_| Ok("null".into())).is_err());
        assert_eq!(
            evaluate("globalThis.handle=()=>42", "null", limits()).unwrap(),
            "42"
        );
    }
}

#[test]
fn interactive_rejects_host_failures_invalid_results_and_unfinished_jobs() {
    let input = JsonTextRef::new("null").unwrap();
    let source = "globalThis.handle=async(x,exchange)=>JSON.parse(await exchange('null'))";
    for result in [Err("denied"), Ok("{broken".into()), Ok("0".repeat(65537))] {
        assert!(evaluate_peer(source, input, limits(), move |_| result).is_err());
    }
    let result = evaluate_peer(
        "globalThis.handle=async(x,exchange)=>{exchange('null');Promise.resolve().then(()=>{while(true){}});return null}",
        input,
        limits(),
        |_| Ok("null".into()),
    );
    assert!(result.is_err());
}

#[test]
fn synchronous_json_round_trip_is_not_source_interpolation() {
    let input = r#"{"text":"'); globalThis.injected = true; //","__proto__":{"test":1}}"#;
    let output = evaluate("globalThis.handle = input => input;", input, limits()).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output).unwrap(),
        serde_json::from_str::<serde_json::Value>(input).unwrap()
    );
}

#[test]
fn no_ambient_host_capabilities_are_available() {
    let output = evaluate(
        "globalThis.handle = () => [typeof process, typeof require, typeof fetch, typeof document, typeof std, typeof os];",
        "null",
        limits(),
    )
    .unwrap();
    assert_eq!(
        output,
        r#"["undefined","undefined","undefined","undefined","undefined","undefined"]"#
    );
}

#[test]
fn each_invocation_has_a_fresh_vm() {
    evaluate(
        "globalThis.privateState = 42; globalThis.handle = () => null;",
        "null",
        limits(),
    )
    .unwrap();
    assert_eq!(
        evaluate(
            "globalThis.handle = () => typeof privateState;",
            "null",
            limits()
        )
        .unwrap(),
        "\"undefined\""
    );
}

#[test]
fn validated_text_keeps_local_budgets_failure_cleanup_and_fresh_vm() {
    let input = ekdys_core::JsonText::new(r#"{"text":"synthetic-private-input"}"#.into()).unwrap();
    let source = "globalThis.handle = x => x;";
    let output = evaluate_validated(source, input.as_validated(), limits()).unwrap();
    assert_eq!(&*output, &*input);
    assert!(!format!("{output:?}").contains("synthetic-private-input"));
    assert!(!format!("{:?}", input.as_validated()).contains("synthetic-private-input"));

    for (source, budget, error) in [
        (
            source,
            Limits {
                max_input_bytes: 4,
                ..limits()
            },
            RuntimeError::InputTooLarge,
        ),
        (
            source,
            Limits {
                max_source_bytes: 4,
                ..limits()
            },
            RuntimeError::SourceTooLarge,
        ),
        (
            source,
            Limits {
                max_output_bytes: 4,
                ..limits()
            },
            RuntimeError::OutputTooLarge,
        ),
        (
            "globalThis.handle = () => 9007199254740992;",
            limits(),
            RuntimeError::InvalidOutput,
        ),
        (
            "globalThis.handle = () => { Promise.resolve().then(() => {}); return 'synthetic-private-result'; };",
            limits(),
            RuntimeError::AsyncUnsupported,
        ),
        (
            "globalThis.handle = () => { while (true) {} };",
            Limits {
                timeout: Duration::from_millis(10),
                ..limits()
            },
            RuntimeError::DeadlineExceeded,
        ),
    ] {
        assert_eq!(
            evaluate_validated(source, input.as_validated(), budget).unwrap_err(),
            error
        );
        assert_eq!(
            &*evaluate_validated(
                "globalThis.handle = x => x;",
                input.as_validated(),
                limits()
            )
            .unwrap(),
            &*input
        );
    }
    evaluate_validated(
        "globalThis.privateState = true; globalThis.handle = () => null;",
        input.as_validated(),
        limits(),
    )
    .unwrap();
    assert_eq!(
        &*evaluate_validated(
            "globalThis.handle = () => typeof privateState;",
            input.as_validated(),
            limits()
        )
        .unwrap(),
        "\"undefined\""
    );
}

#[test]
fn runtime_and_interrupt_capture_are_released_on_every_exit_path() {
    let ordinary = limits();
    let cases = [
        (
            "const cycle = {}; cycle.self = cycle; globalThis.handle = () => null;",
            ordinary,
            Ok("null"),
        ),
        (
            "const retained = 'x'.repeat(200000); throw new Error('opaque');",
            ordinary,
            Err(RuntimeError::Script),
        ),
        (
            "globalThis.handle = () => { throw new Error('opaque'); };",
            ordinary,
            Err(RuntimeError::Script),
        ),
        (
            "globalThis.handle = () => ({get value() { throw new Error('opaque'); }});",
            ordinary,
            Err(RuntimeError::InvalidOutput),
        ),
        (
            "globalThis.handle = () => ({value: new Number(NaN)});",
            ordinary,
            Err(RuntimeError::InvalidOutput),
        ),
        (
            "globalThis.handle = () => Object.assign(new Number(NaN), {valueOf() {return 5;}});",
            ordinary,
            Ok("5"),
        ),
        (
            "globalThis.handle = () => Object.assign(new Number(1), {valueOf() {throw new TypeError('opaque');}});",
            ordinary,
            Err(RuntimeError::InvalidOutput),
        ),
        (
            "globalThis.handle = () => Object.assign(new Number(1), {valueOf() {while (true) {}}});",
            Limits {
                timeout: Duration::from_millis(10),
                ..ordinary
            },
            Err(RuntimeError::DeadlineExceeded),
        ),
        (
            "globalThis.handle = () => Object.assign(new Number(1), {valueOf() {const retained = []; while (true) retained.push('x'.repeat(100000));}});",
            Limits {
                timeout: Duration::from_secs(2),
                ..ordinary
            },
            Err(RuntimeError::InvalidOutput),
        ),
        (
            "const unused = null;",
            ordinary,
            Err(RuntimeError::MissingHandler),
        ),
        (
            "globalThis.handle = async () => null;",
            ordinary,
            Err(RuntimeError::AsyncUnsupported),
        ),
        (
            "globalThis.handle = () => 'x'.repeat(40000);",
            ordinary,
            Err(RuntimeError::OutputTooLarge),
        ),
        (
            "globalThis.handle = () => { const cycle = {}; cycle.self = cycle; return cycle; };",
            ordinary,
            Err(RuntimeError::InvalidOutput),
        ),
        (
            "const retained = 'x'.repeat(200000); Promise.resolve().then(() => retained); globalThis.handle = () => null;",
            ordinary,
            Err(RuntimeError::AsyncUnsupported),
        ),
        (
            "globalThis.handle = () => { Promise.resolve().then(() => null); return null; };",
            ordinary,
            Err(RuntimeError::AsyncUnsupported),
        ),
        (
            "globalThis.handle = () => ({toJSON() { Promise.resolve().then(() => {}); return 'synthetic-private-result'.repeat(100); }});",
            ordinary,
            Err(RuntimeError::AsyncUnsupported),
        ),
        (
            "globalThis.handle = () => ({get value() { Promise.resolve().then(() => {}); return 'synthetic-private-result'; }});",
            ordinary,
            Err(RuntimeError::AsyncUnsupported),
        ),
        (
            "globalThis.handle = () => { while (true) {} };",
            Limits {
                timeout: Duration::from_millis(10),
                ..ordinary
            },
            Err(RuntimeError::DeadlineExceeded),
        ),
        (
            "while (true) {}",
            Limits {
                timeout: Duration::from_millis(10),
                ..ordinary
            },
            Err(RuntimeError::DeadlineExceeded),
        ),
        (
            "globalThis.handle = () => ({toJSON() { while (true) {} }});",
            Limits {
                timeout: Duration::from_millis(10),
                ..ordinary
            },
            Err(RuntimeError::DeadlineExceeded),
        ),
        (
            "const retained = []; while (true) retained.push('x'.repeat(100000));",
            Limits {
                timeout: Duration::from_secs(2),
                ..ordinary
            },
            Err(RuntimeError::Script),
        ),
        (
            "globalThis.handle = () => null;",
            Limits {
                memory_bytes: 1,
                ..ordinary
            },
            Err(RuntimeError::Initialization),
        ),
    ];

    for (source, budget, expected) in cases {
        let runtime = Runtime::new().unwrap();
        let runtime_weak = runtime.weak();
        let interrupt = Rc::new(EvaluationState::default());
        let interrupt_weak = Rc::downgrade(&interrupt);
        let deadline = Instant::now().checked_add(budget.timeout).unwrap();
        let result = evaluate_in_runtime(
            &runtime,
            source,
            "null",
            budget,
            deadline,
            interrupt,
            (None, None),
        );
        assert_eq!(result.as_deref().map_err(|error| *error), expected);
        // The registered interrupt owns its capture until the actual VM
        // teardown; neither the observer nor the returned Rust result does.
        assert!(interrupt_weak.upgrade().is_some());
        drop(runtime);
        assert!(runtime_weak.try_ref().is_none());
        assert!(interrupt_weak.upgrade().is_none());
    }
}

#[test]
fn expired_invocation_retires_before_setting_up_the_context() {
    let runtime = Runtime::new().unwrap();
    let interrupt = Rc::new(EvaluationState::default());
    let budget = Limits {
        memory_bytes: 1,
        ..limits()
    };
    let result = evaluate_in_runtime(
        &runtime,
        "globalThis.handle = () => null;",
        "null",
        budget,
        Instant::now(),
        Rc::clone(&interrupt),
        (None, None),
    );
    assert_eq!(result.unwrap_err(), RuntimeError::DeadlineExceeded);
    assert_eq!(Rc::strong_count(&interrupt), 1);
    assert_eq!(
        evaluate("globalThis.handle = () => 7;", "null", limits()).unwrap(),
        "7"
    );
}

#[test]
fn source_handler_and_serialization_loops_are_interrupted() {
    for source in [
        "while (true) {}",
        "globalThis.handle = () => { while (true) {} };",
        "globalThis.handle = () => ({toJSON() {while (true) {}}});",
        "globalThis.handle = () => ({get value() {while (true) {}}});",
        "Object.defineProperty(globalThis, 'handle', {get() {while (true) {}}});",
    ] {
        assert_eq!(
            evaluate(source, "null", limits()),
            Err(RuntimeError::DeadlineExceeded)
        );
    }
    assert_eq!(
        evaluate("globalThis.handle = () => 7;", "null", limits()).unwrap(),
        "7"
    );
}

#[test]
fn memory_exhaustion_fails_without_poisoning_the_next_vm() {
    let memory_limits = Limits {
        timeout: Duration::from_secs(2),
        ..limits()
    };
    assert_eq!(
        evaluate(
            "const retained = []; while (true) retained.push('x'.repeat(100000));",
            "null",
            memory_limits
        ),
        Err(RuntimeError::Script)
    );
    assert_eq!(
        evaluate("globalThis.handle = () => true;", "null", limits()).unwrap(),
        "true"
    );
}

#[test]
fn recursive_stack_exhaustion_is_an_execution_error() {
    assert_eq!(
        evaluate(
            "globalThis.handle = () => { const recurse = () => recurse(); return recurse(); };",
            "null",
            Limits {
                timeout: Duration::from_secs(2),
                ..limits()
            }
        ),
        Err(RuntimeError::Script)
    );
}

#[test]
fn promises_and_pending_jobs_are_not_executed() {
    for source in [
        "globalThis.handle = async () => 1;",
        "Promise.resolve().then(() => {}); globalThis.handle = () => null;",
        "globalThis.handle = () => { Promise.resolve().then(() => {}); return null; };",
        "globalThis.handle = () => ({toJSON() { Promise.resolve().then(() => {}); return null; }});",
        "globalThis.handle = () => ({toJSON() { Promise.resolve().then(() => {}); return 'synthetic-private-result'.repeat(100); }});",
        "globalThis.handle = () => ({get value() { Promise.resolve().then(() => {}); return 'synthetic-private-result'; }});",
    ] {
        assert_eq!(
            evaluate(source, "null", limits()),
            Err(RuntimeError::AsyncUnsupported)
        );
        assert_eq!(
            evaluate("globalThis.handle = x => x;", "[1,null]", limits()).unwrap(),
            "[1,null]"
        );
    }
}

#[test]
fn invalid_outputs_and_missing_handlers_fail_explicitly() {
    for source in [
        "globalThis.handle = () => undefined;",
        "globalThis.handle = () => 1n;",
        "globalThis.handle = () => NaN;",
        "globalThis.handle = () => ({value: undefined});",
        "globalThis.handle = () => [Infinity];",
        "globalThis.handle = () => ({value: () => null});",
        "globalThis.handle = () => ({value: Promise.resolve(1)});",
        "globalThis.handle = () => ({value: 1n});",
        "globalThis.handle = () => ({value: Symbol('opaque')});",
        "globalThis.handle = () => [,];",
        "globalThis.handle = () => '\\uD800';",
        "globalThis.handle = () => ({['\\uDFFF']: 1});",
        "globalThis.handle = () => { const value = {}; value.self = value; return value; };",
    ] {
        assert_eq!(
            evaluate(source, "null", limits()),
            Err(RuntimeError::InvalidOutput)
        );
    }
    assert_eq!(
        evaluate("const unused = 1;", "null", limits()),
        Err(RuntimeError::MissingHandler)
    );
}

#[test]
fn boxed_numbers_validate_the_actual_conversion_and_recover_after_rejection() {
    assert_eq!(
        evaluate(
            "globalThis.handle = () => ({value: new Number(7)});",
            "null",
            limits()
        )
        .unwrap(),
        r#"{"value":7}"#
    );
    for expression in [
        "new Number(NaN)",
        "({value: new Number(Infinity)})",
        "[new Number(-Infinity)]",
        "new Number(9007199254740992)",
        "Object.assign(new Number(1), {[Symbol.toPrimitive]: () => NaN})",
        "Object.assign(new Number(1), {[Symbol.toPrimitive]: () => 1n})",
        "Object.assign(new Number(1), {valueOf() {throw new TypeError('private');}})",
        "Object.assign(Object.setPrototypeOf(new Number(1), null), {[Symbol.toPrimitive]: () => Infinity})",
        "({toJSON() {return new Number(NaN);}})",
    ] {
        let source = format!("globalThis.handle = () => ({expression});");
        assert_eq!(
            evaluate(&source, "null", limits()),
            Err(RuntimeError::InvalidOutput),
            "{expression}"
        );
        assert_eq!(
            evaluate(
                "globalThis.handle = () => ({value: new Number(11)});",
                "null",
                limits()
            )
            .unwrap(),
            r#"{"value":11}"#
        );
    }
    assert_eq!(
        evaluate(
            "globalThis.handle = () => Object.assign(new Number(NaN), {valueOf() {return 5;}});",
            "null",
            limits()
        )
        .unwrap(),
        "5"
    );
}

#[test]
fn number_validation_preserves_single_reads_and_native_object_serialization() {
    let source = r#"
        const counts = {property: 0, primitiveGetter: 0, conversion: 0, tag: 0, ordinary: 0, toJSON: 0};
        const number = new Number(NaN);
        Object.defineProperties(number, {
            [Symbol.toPrimitive]: {get() {
                counts.primitiveGetter++;
                return hint => {
                    if (hint !== 'number') throw new Error('wrong hint');
                    return ++counts.conversion === 1 ? 5 : NaN;
                };
            }},
            [Symbol.toStringTag]: {get() {counts.tag++; throw new Error('brand getter');}}
        });
        const ordinary = {
            [Symbol.toStringTag]: 'Number',
            valueOf() {counts.ordinary++; throw new Error('ordinary conversion');},
            value: 3
        };
        Object.defineProperty(ordinary, 'valueOf', {enumerable: false});
        const payload = {
            get number() {counts.property++; return number;},
            ordinary,
            nullPrototype: Object.assign(Object.create(null), {value: 4}),
            proxy: new Proxy({value: 6}, {getPrototypeOf() {throw new Error('prototype trap');}}),
            toJSON: {toJSON() {counts.toJSON++; return new Number(8);}},
            string: new String('ok'), boolean: new Boolean(false), counts
        };
        globalThis.handle = () => payload;
    "#;
    let output = evaluate(source, "null", limits()).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output).unwrap(),
        serde_json::json!({
            "number": 5, "ordinary": {"value": 3}, "nullPrototype": {"value": 4},
            "proxy": {"value": 6}, "toJSON": 8, "string": "ok", "boolean": false,
            "counts": {"property": 1, "primitiveGetter": 1, "conversion": 1, "tag": 0, "ordinary": 0, "toJSON": 1}
        })
    );
}

#[test]
fn plugin_mutation_cannot_replace_number_validation_or_run_error_hooks() {
    let source = r#"
        const OriginalNumber = Number;
        const OriginalError = Error;
        const number = new OriginalNumber(1);
        number[Symbol.toPrimitive] = () => NaN;
        Object.setPrototypeOf(number, null);
        const valid = new OriginalNumber(NaN);
        valid[Symbol.toPrimitive] = () => 5;
        OriginalNumber.prototype.valueOf = () => 0;
        globalThis.Number = () => 0;
        globalThis.TypeError = function FakeError() {};
        Reflect.apply = () => 0;
        Object.getPrototypeOf = () => null;
        Object.hasOwn = () => true;
        OriginalError.isError = () => true;
        for (const key of ['stackTraceLimit', 'prepareStackTrace']) {
            if (Reflect.set(OriginalError, key, () => {throw new OriginalError('hook');}))
                throw new OriginalError('mutable hook');
        }
        globalThis.handle = invalid => ({value: invalid ? number : valid});
    "#;
    assert_eq!(
        evaluate(source, "false", limits()).unwrap(),
        r#"{"value":5}"#
    );
    assert_eq!(
        evaluate(source, "true", limits()),
        Err(RuntimeError::InvalidOutput)
    );
    assert_eq!(
        evaluate("globalThis.handle = () => ({value: 9});", "null", limits()).unwrap(),
        r#"{"value":9}"#
    );
}

#[test]
fn plugin_exceptions_do_not_disclose_details() {
    let error = evaluate("throw new Error('secret-token');", "null", limits()).unwrap_err();
    assert_eq!(error, RuntimeError::Script);
    assert!(!error.to_string().contains("secret-token"));
}

#[test]
fn replacing_global_json_functions_does_not_change_host_validation() {
    assert_eq!(
        evaluate(
            "JSON.stringify = () => 'false'; JSON.parse = () => 'changed'; globalThis.handle = value => value;",
            "true",
            limits()
        )
        .unwrap(),
        "true"
    );
}

#[test]
fn source_input_and_utf8_output_have_separate_limits() {
    let small = Limits {
        max_source_bytes: 1,
        ..limits()
    };
    assert_eq!(
        evaluate("globalThis.handle = () => null;", "null", small),
        Err(RuntimeError::SourceTooLarge)
    );
    let small = Limits {
        max_input_bytes: 1,
        ..limits()
    };
    assert_eq!(
        evaluate("globalThis.handle = input => input;", "null", small),
        Err(RuntimeError::InputTooLarge)
    );
    let small = Limits {
        max_output_bytes: 5,
        ..limits()
    };
    assert_eq!(
        evaluate("globalThis.handle = () => '界界';", "null", small),
        Err(RuntimeError::OutputTooLarge)
    );
    assert_eq!(
        evaluate("globalThis.handle = () => 'x'.repeat(1000);", "null", small),
        Err(RuntimeError::OutputTooLarge)
    );
    // A definitely oversized prefix must stop before a later hostile getter.
    assert_eq!(
        evaluate(
            "globalThis.handle = () => ({first: 'x'.repeat(1000), get later() {while (true) {}}});",
            "null",
            small
        ),
        Err(RuntimeError::OutputTooLarge)
    );
    assert_eq!(
        evaluate("globalThis.handle = x => x;", "null", small).unwrap(),
        "null"
    );
}

#[test]
fn byte_budgets_accept_the_exact_boundary_and_reject_one_byte_less() {
    let source = "/* 界 */ globalThis.handle = x => x;";
    let input = "\"界\"";
    let exact = Limits {
        max_source_bytes: source.len(),
        max_input_bytes: input.len(),
        max_output_bytes: input.len(),
        ..limits()
    };
    assert_eq!(evaluate(source, input, exact).unwrap(), input);
    for (budget, error) in [
        (
            Limits {
                max_source_bytes: source.len() - 1,
                ..exact
            },
            RuntimeError::SourceTooLarge,
        ),
        (
            Limits {
                max_input_bytes: input.len() - 1,
                ..exact
            },
            RuntimeError::InputTooLarge,
        ),
        (
            Limits {
                max_output_bytes: input.len() - 1,
                ..exact
            },
            RuntimeError::OutputTooLarge,
        ),
    ] {
        assert_eq!(evaluate(source, input, budget), Err(error));
    }
    // Quotes, escapes, UTF-8, separators and repeated (non-cyclic) references
    // retain the exact final byte limit despite the earlier conservative bound.
    for source in [
        "globalThis.handle = () => ({'界\\n': ['界', '\\u0000', '\\\"', '\\\\', -12.25, true, null]});",
        "globalThis.handle = () => {const x = {a:1}; return [x,x];};",
        "globalThis.handle = () => ({toJSON() {return new String('界');}});",
        "globalThis.handle = () => [new Boolean(true), new Number(2), new String('')];",
    ] {
        let output = evaluate(source, "null", limits()).unwrap();
        assert_eq!(
            evaluate(
                source,
                "null",
                Limits {
                    max_output_bytes: output.len(),
                    ..limits()
                }
            )
            .unwrap(),
            output
        );
        assert_eq!(
            evaluate(
                source,
                "null",
                Limits {
                    max_output_bytes: output.len() - 1,
                    ..limits()
                }
            ),
            Err(RuntimeError::OutputTooLarge)
        );
    }
}

#[test]
fn invalid_limits_and_invalid_or_unsafe_json_are_rejected() {
    for invalid in [
        Limits {
            memory_bytes: 0,
            ..limits()
        },
        Limits {
            stack_bytes: 0,
            ..limits()
        },
        Limits {
            timeout: Duration::ZERO,
            ..limits()
        },
        Limits {
            max_source_bytes: 0,
            ..limits()
        },
        Limits {
            max_input_bytes: 0,
            ..limits()
        },
        Limits {
            max_output_bytes: 0,
            ..limits()
        },
        Limits {
            timeout: Duration::MAX,
            ..limits()
        },
    ] {
        assert_eq!(
            evaluate("", "null", invalid),
            Err(RuntimeError::InvalidLimits)
        );
    }
    for input in [
        "{",
        "9007199254740992",
        "[9007199254740992]",
        "9007199254740992.0",
        "1e100",
        "1e999",
    ] {
        assert_eq!(
            evaluate("globalThis.handle = x => x;", input, limits()),
            Err(RuntimeError::InvalidInput)
        );
    }
    assert_eq!(
        evaluate(
            "globalThis.handle = () => 9007199254740992;",
            "null",
            limits()
        ),
        Err(RuntimeError::InvalidOutput)
    );
}

#[test]
fn depth_boundary_is_consistent_for_input_and_output() {
    let at_limit = format!("{}null{}", "[".repeat(32), "]".repeat(32));
    let too_deep = format!("[{}]", at_limit);
    let empty_too_deep = format!("{}{}", "[".repeat(33), "]".repeat(33));
    assert_eq!(
        evaluate("globalThis.handle = x => x;", &at_limit, limits()).unwrap(),
        at_limit
    );
    assert_eq!(
        evaluate("globalThis.handle = x => x;", &too_deep, limits()),
        Err(RuntimeError::InvalidInput)
    );
    assert_eq!(
        evaluate("globalThis.handle = x => x;", &empty_too_deep, limits()),
        Err(RuntimeError::InvalidInput)
    );
    assert_eq!(
        evaluate(
            "globalThis.handle = () => { let x = null; for(let i=0;i<33;i++) x=[x]; return x; };",
            "null",
            limits()
        ),
        Err(RuntimeError::InvalidOutput)
    );
}
