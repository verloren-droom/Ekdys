import vm from "node:vm";

export function loadHandler(source, clock) {
  const context = vm.createContext(Object.create(null), { codeGeneration: { strings: false, wasm: false } });
  if (clock !== undefined) {
    context.clock = clock;
    vm.runInContext("Date.now = clock", context, { timeout: 100 });
  }
  new vm.Script(source).runInContext(context, { timeout: 100 });
  const invoke = new vm.Script("JSON.stringify(handle(input))");
  return input => {
    context.input = input;
    return invoke.runInContext(context, { timeout: 100 });
  };
}
