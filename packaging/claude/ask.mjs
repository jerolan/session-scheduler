// Private stdio. Questions and tool permissions have distinct callbacks.
import {query} from '@anthropic-ai/claude-agent-sdk'
import {createInterface} from 'node:readline'

const input=createInterface({input:process.stdin})
const controller=new AbortController()
const deny={behavior:'deny',message:'This operation is not available through Scheduler.'}
const send=frame=>process.stdout.write(JSON.stringify(frame)+'\n')
const approvals=new Map()
let interrupted=false
let pending
input.once('close',()=>controller.abort())
function cancel(){
  if(!pending)return
  const {id,resolve}=pending
  pending=undefined
  resolve(deny)
  send({type:'cancelled',id})
}
async function run({session, resume, executable, prompt, permissionMode}){
  const options={
    ...(resume?{resume:session}:{sessionId:session}),
    pathToClaudeCodeExecutable:executable, cwd:process.cwd(),
    abortController:controller, permissionMode,
    allowDangerouslySkipPermissions:permissionMode==='bypassPermissions',
    tools:['AskUserQuestion','Read','Glob','Grep','Edit','Write','Bash'],
    strictMcpConfig:true, disallowedTools:['mcp__*'],
    extraArgs:{'disable-slash-commands':null},
    canUseTool(name,input,ctx){
      const {questions}=input
      if(name!=='AskUserQuestion'){
        const id=ctx.toolUseID
        if(!['Read','Glob','Grep','Edit','Write','Bash'].includes(name)||ctx.signal.aborted||ctx.agentID||
           !/^[a-zA-Z0-9_-]{1,128}$/.test(id??'')||approvals.has(id))return deny
        const rules=(ctx.suggestions??[]).filter(s=>s.type==='addRules' && s.behavior==='allow' &&
          s.rules.length && s.rules.every(rule=>rule.toolName===name)).map(s=>({...s,destination:'session'}))
        return new Promise(resolve=>{
          approvals.set(id,{resolve,input,rules})
          ctx.signal.addEventListener('abort',()=>{
            if(approvals.delete(id)){resolve(deny);send({type:'withdrawn',id})}
          },{once:true})
          send({type:'approval',id,action:{name,input,rules}})
        })
      }
      if(name!=='AskUserQuestion'||pending||ctx.signal.aborted||ctx.agentID||
         !/^[a-zA-Z0-9_-]{1,128}$/.test(ctx.toolUseID??'')||
         !Array.isArray(questions)||!questions.length||
         questions.some(q=>typeof q.question!=='string'||!q.question||!Array.isArray(q.options)||
            !q.options.length||q.options.some(o=>typeof o.label!=='string'||!o.label))||
         new Set(questions.map(q=>q.question)).size!==questions.length)return deny
      return new Promise(resolve=>{
        const id=ctx.toolUseID
        pending={id,questions,resolve}
        ctx.signal.addEventListener('abort',()=>{if(pending?.id===id)cancel()},{once:true})
        send({type:'question',id,questions:questions.map(({question,multiSelect,options})=>({
          question,key:question,multiSelect:multiSelect===true,options:options.map(({label})=>({label}))
        }))})
      })
    }
  }
  for await(const msg of query({prompt,options})){
    if(interrupted)break
    if(msg.session_id && msg.session_id!==session)throw Error()
    if(msg.type==='user' && pending?.answered && Array.isArray(msg.message?.content)){
      const receipt=msg.message.content.find(c=>c.type==='tool_result' && c.tool_use_id===pending.id)
      if(receipt){
        send({type:receipt.is_error?'cancelled':'answered',id:pending.id})
        pending=undefined
      }
    }
    if(msg.type==='result'){
      if(interrupted)break
    if(msg.session_id!==session || pending)throw Error()
      send({type:'result',session,ok:msg.subtype==='success'&&msg.is_error===false,text:msg.result})
      return
    }
  }
  throw Error()
}
input.once('line',line=>{
  input.on('line',raw=>{
    const reply=JSON.parse(raw)
    if(reply.type==='interrupt'){
      interrupted=true
      controller.abort()
      return
    }
    if(reply.type==='approval'){
      const slot=approvals.get(reply.id)
      if(!slot)return
      approvals.delete(reply.id)
      slot.resolve(reply.decision==='reject' ? {behavior:'deny',message:reply.reason??'Denied by Dot'} :
        {behavior:'allow',updatedInput:slot.input,...(reply.decision==='always'?{updatedPermissions:slot.rules}:{})})
      send({type:'accepted',id:reply.id})
      return
    }
    if(!pending||pending.answered||pending.id!==reply.id)return
    pending.answered=true
    pending.resolve({behavior:'allow',updatedInput:{questions:pending.questions,answers:reply.answer}})
  })
  run(JSON.parse(line)).catch(()=>{if(interrupted)send({type:'interrupted'});else process.exitCode=1}).finally(()=>{
    input.close()
    process.stdin.unref()
  })
})
