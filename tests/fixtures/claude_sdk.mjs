// Local stream-json peer for the real Claude Agent SDK. Never executes tools.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
const session_id = args.find(arg => /^--(session-id|resume)=/.test(arg))?.split("=")[1];
assert.ok(session_id);
const lines = createInterface({ input: process.stdin })[Symbol.asyncIterator]();
async function receive() {
  const { value, done } = await lines.next();
  assert.ok(!done, "SDK closed stdin before completing the turn");
  return JSON.parse(value);
}
function send(message) {
  console.log(JSON.stringify(message));
}
function event(message) {
  send({ ...message, session_id, uuid: randomUUID() });
}

const init = await receive();
assert.equal(init.request.subtype, "initialize");
send({ type: "control_response", response: {
  subtype: "success", request_id: init.request_id,
  response: { commands: [], models: [], agents: [], account: {} },
} });
const user=await receive();
assert.equal(user.type, "user");
const resumed = args.some(arg=>arg.startsWith("--resume="));
function flag(name) {
  return args.find(a=>a.startsWith(name+'='))?.slice(name.length+1) ?? args[args.indexOf(name)+1];
}
const tools = flag('--tools').split(',');
assert.ok(tools.includes('AskUserQuestion') && tools.includes('Edit'));
const expected = user.message.content[0].text;
const mode = flag('--permission-mode');
if (['acceptEdits','auto','bypassPermissions'].includes(expected)) {
  assert.ok(resumed);
  event({ type: 'result', subtype: 'success', is_error: false, result: mode });
  await lines.return();
  process.exit(0);
}
assert.equal(resumed,expected === 'continue');
assert.equal(mode,'default');
assert.ok(!args.some(arg=>arg.includes("bypassPermissions")||arg.includes("dangerously-skip")));

async function permission(name, input, id) {
  event({ type: "assistant", parent_tool_use_id: null, message: {
    role: "assistant", id: randomUUID(), type: "message",
    content: [{ type: "tool_use", id, name, input }],
  } });
  const request_id = randomUUID();
  send({ type: "control_request", request_id, request: {
    subtype: "can_use_tool", tool_name: name, input, tool_use_id: id,
    ...(name==='Edit'?{permission_suggestions:[{type:'addRules',behavior:'allow',destination:'session',rules:[{toolName:'Edit',ruleContent:'a.txt'}]}]}:{}),
  } });
  const reply = await receive();
  assert.equal(reply.type, "control_response");
  assert.equal(reply.response.request_id, request_id);
  assert.equal(reply.response.subtype, "success");
  return reply.response.response;
}
function result(id, content, is_error) {
  event({ type: "user", parent_tool_use_id: null, message: {
    role: "user", content: [{ type: "tool_result", tool_use_id: id, content, is_error }],
  } });
}

if (expected !== "restart hold") {
const denied = await permission("Bash", { command: "echo forbidden" }, "toolu_bash");
assert.equal(denied.behavior, "deny");
assert.equal(denied.message, "Keep original");
result("toolu_bash", "Denied", true);
const edit = {file_path:'a.txt',old_string:'a',new_string:'b'};
const allowed = await permission('Edit',edit,'toolu_edit');
assert.equal(allowed.behavior,'allow');
assert.deepEqual(allowed.updatedInput,edit);
if(resumed) assert.deepEqual(allowed.updatedPermissions,[{type:'addRules',behavior:'allow',destination:'session',rules:[{toolName:'Edit',ruleContent:'a.txt'}]}]);
else assert.equal(allowed.updatedPermissions,undefined);
result('toolu_edit','Edited',false);
}
const questions = [{
  question: "Color?", header: "Color", multiSelect: resumed,
  options: ["Blue", "Red"].map(label => ({ label, description: "Choose " + label })),
}];
const answer = await permission("AskUserQuestion", { questions }, "toolu_trial");
assert.equal(answer.behavior, "allow");
assert.deepEqual(answer.updatedInput, { questions, answers: { "Color?": resumed ? ["Blue", "Red"] : "Blue" } });
result("toolu_trial", "Blue", false);
event({ type: "result", subtype: "success", is_error: false, result: "Blue" });
await lines.return();
