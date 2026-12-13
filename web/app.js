"use strict";
const $=id=>document.getElementById(id);
let state=null,busy=false,polling=false,closed=false,points=[],archiveGeneration=null,setupExperiment=null,archiveRows=[],dialogSource=null,dialogLoading=false,dialogRevision=0,lastAssistance=null;
const archiveId=new URLSearchParams(location.hash.slice(1)).get("archive");
const readOnly=archiveId!==null;
const initialFork=new URLSearchParams(location.hash.slice(1)).get("fork");
let forkOpened=false,openingDialog=false;
const groups=["Рецепторы","Мотивация","Ассоциации","Эффекторы","Резерв"],palette=["#5bb7ef","#f0b968","#b99ce9","#56c8b7","#536674"];
const role=n=>typeof n.role==="string"?n.role:Object.keys(n.role)[0];
const group=n=>["Receptor","Motivation","Association","Effector","Reserve"].indexOf(role(n));
const actionNames={Wait:"ожидание",North:"север",East:"восток",South:"юг",West:"запад",Eat:"еда",Drink:"питьё",Rest:"отдых"};
const kinds=["пусто","стена","пища","вода","опасность"];
const dirs=["под агентом","север","восток","юг","запад"];
function name(n,i){
 const r=role(n);if(r==="Receptor"){let k=n.role.Receptor;return k===29?"Постоянный сигнал":dirs[Math.floor(k/5)]+" · "+kinds[k%5];}
 if(r==="Motivation")return ({Energy:"Голод",Water:"Жажда",Stamina:"Усталость",Health:"Повреждение"})[n.role.Motivation];
 if(r==="Effector")return actionNames[n.role.Effector];return (r==="Reserve"?"Резерв":"Ассоциация")+" #"+i;
}
function bar(parent,label,v,color){const row=document.createElement("div");row.className="bar";const a=document.createElement("span");a.textContent=label;const track=document.createElement("div");track.className="track";const fill=document.createElement("div");fill.className="fill";fill.style.width=Math.max(0,Math.min(100,v*100))+"%";fill.style.background=color;track.append(fill);const b=document.createElement("span");b.textContent=(v*100).toFixed(0)+"%";row.append(a,track,b);parent.append(row);}
function drawWorld(){const c=$("world"),ctx=c.getContext("2d"),[w,h]=state.dimensions,s=c.width/w;
 ctx.fillStyle="#101b23";ctx.fillRect(0,0,c.width,c.height);
 state.tiles.forEach((t,i)=>{const x=i%w,y=Math.floor(i/w),k=typeof t==="object"?"Food":t;ctx.fillStyle=({Empty:"#192833",Wall:"#637584",Food:"#90c96d",Water:"#3479a4",Hazard:"#a34f53"})[k];ctx.fillRect(x*s+1,y*s+1,s-2,s-2);if(k==="Food"){ctx.fillStyle="#24422a";ctx.fillRect(x*s+3,y*s+s-5,(s-6)*Math.min(t.Food/1000,1),2);}});
 if($("heatmap").checked&&state.stats){const visits=state.stats.visits,max=Math.max(1,...visits);visits.forEach((v,i)=>{if(!v)return;ctx.fillStyle="rgba(255,176,77,"+(0.10+0.65*Math.log1p(v)/Math.log1p(max))+")";ctx.fillRect((i%w)*s+1,Math.floor(i/w)*s+1,s-2,s-2);});}
 const p=state.position;ctx.strokeStyle="#79d9ff";ctx.lineWidth=1.5;for(const [dx,dy] of [[0,0],[0,-1],[1,0],[0,1],[-1,0]]){ctx.strokeRect((p.x+dx)*s+2,(p.y+dy)*s+2,s-4,s-4);}
 ctx.fillStyle=state.vitals.health?"#e1faff":"#ff8b87";ctx.beginPath();ctx.arc((p.x+.5)*s,(p.y+.5)*s,s*.29,0,Math.PI*2);ctx.fill();
}
function graph(){const c=$("graph"),ctx=c.getContext("2d"),w=c.width,h=c.height,selected=Number($("node").value),winner=state.last?.transition.selected;
 ctx.clearRect(0,0,w,h);points=Array(state.nodes.length).fill(null);
 for(let g=0;g<5;g++){const ns=state.nodes.map((n,i)=>[n,i]).filter(([n,i])=>group(n)===g&&(g!==4||$("reserve").checked||i===selected||n.activity>0));
 const x0=12+g*w/5;ctx.fillStyle=palette[g];ctx.font="12px system-ui";ctx.fillText(groups[g],x0,20);
 const cols=Math.max(1,Math.ceil(Math.sqrt(ns.length/3))),rows=Math.max(1,Math.ceil(ns.length/cols));
 ns.forEach(([n,i],j)=>{points[i]={x:x0+7+(j%cols)*(w/5-25)/Math.max(1,cols-1),y:42+Math.floor(j/cols)*(h-65)/Math.max(1,rows-1),r:Math.max(2,Math.min(8,150/Math.max(1,rows)))};});}
 for(const e of state.edges){const a=points[e.from],b=points[e.to];if(!a||!b)continue;const focus=e.from===selected||e.to===selected;if(state.edges.length>2000&&!focus)continue;ctx.strokeStyle=e.weight<0?"#f18a86":"#56c8b7";ctx.globalAlpha=focus?.9:.12+Math.abs(e.weight)*.25;ctx.lineWidth=focus?1.8:0.6;ctx.beginPath();ctx.moveTo(a.x,a.y);ctx.lineTo(b.x,b.y);ctx.stroke();}
 ctx.globalAlpha=1;state.nodes.forEach((n,i)=>{const p=points[i];if(!p)return;ctx.fillStyle=palette[group(n)]||"#aaa";ctx.globalAlpha=.3+.7*n.activity;ctx.beginPath();ctx.arc(p.x,p.y,p.r,0,Math.PI*2);ctx.fill();ctx.globalAlpha=1;if(i===winner||i===selected){ctx.strokeStyle=i===winner?"#fff0aa":"#ffffff";ctx.lineWidth=1.5;ctx.beginPath();ctx.arc(p.x,p.y,p.r+3,0,Math.PI*2);ctx.stroke();}});
 const n=state.nodes[selected];if(!n){$("inspect").textContent="Выберите узел";return;}
 const lines=state.edges.filter(e=>e.from===selected||e.to===selected);$("inspect").textContent="#"+selected+" · "+name(n,selected)+"\nАктивность "+n.activity.toFixed(4)+" · усталость "+n.fatigue.toFixed(4)+"\n"+(state.edges.length>2000?"Большая сеть: показаны связи выбранного узла.\n":"")+"Связей: "+lines.length+"\n"+lines.slice(0,15).map(e=>e.from+" → "+e.to+" : "+e.weight.toFixed(4)).join(" · ");
}
function history(){const c=$("history"),ctx=c.getContext("2d"),w=c.width,h=c.height;ctx.clearRect(0,0,w,h);const data=state.history;if(!data.length){$("historyRange").textContent="Нет отсчётов";return;}
 const t0=data[0].tick,t1=data.at(-1).tick;
 for(let i=0;i<=4;i++){ctx.strokeStyle="#2c3b48";ctx.beginPath();ctx.moveTo(32,10+i*(h-30)/4);ctx.lineTo(w-10,10+i*(h-30)/4);ctx.stroke();ctx.fillStyle="#9aafbd";ctx.font="11px system-ui";ctx.fillText(100-i*25+"%",0,14+i*(h-30)/4);}
 for(const [k,color] of [["energy","#93d77c"],["hydration","#5bb7ef"],["health","#f18a86"],["stamina","#aab8c5"]]){ctx.strokeStyle=color;ctx.lineWidth=1.7;ctx.beginPath();data.forEach((d,i)=>{const x=32+(d.tick-t0)/Math.max(1,t1-t0)*(w-42),y=10+(1-d.vitals[k]/1000)*(h-30);if(i)ctx.lineTo(x,y);else ctx.moveTo(x,y);});ctx.stroke();}
 $("historyRange").textContent="Такты "+t0+"–"+t1+" · последние "+data.length+" отсчётов";
}
function growthChart(){const c=$("growthChart"),ctx=c.getContext("2d"),w=c.width,h=c.height,d=state.history;ctx.clearRect(0,0,w,h);if(!d.length)return;
 const t0=d[0].tick,t1=d.at(-1).tick;
 for(const [k,color] of [["associations","#b99ce9"],["edges","#56c8b7"]]){
 const max=Math.max(1,...d.map(v=>v[k]));ctx.strokeStyle=color;ctx.lineWidth=1.6;ctx.beginPath();
 d.forEach((v,i)=>{const x=8+(v.tick-t0)/Math.max(1,t1-t0)*(w-16),y=18+(1-v[k]/max)*(h-28);if(i)ctx.lineTo(x,y);else ctx.moveTo(x,y);});ctx.stroke();ctx.fillStyle=color;ctx.font="11px system-ui";ctx.fillText(k==="edges"?"Связи: "+max:"Ассоциации: "+max,k==="edges"?w/2:8,12);}
}
function renderPlanner(s){
 const p=s.planner,c=$("memoryMap"),ctx=c.getContext("2d"),[w,h]=s.dimensions,cell=c.width/w;
 $("planning").checked=!!s.planning;$("planning").disabled=s.running||readOnly;
 const actual=Math.round((s.config?.planning_assistance??1)*100);
 if(lastAssistance!==actual){lastAssistance=actual;$("assistance").value=actual;}
 $("assistance").disabled=s.running||readOnly;$("applyAssistance").disabled=s.running||readOnly;
 $("assistanceInfo").textContent="Действует: "+actual+"%";
 ctx.fillStyle="#101b23";ctx.fillRect(0,0,c.width,c.height);
 $("planInfo").textContent=s.planning?"P0 включён. Ожидание плана.":(p?"P0 выключен. Показана сохранённая память.":"P0 выключен. Пространственная память не собиралась.");
 $("planStats").textContent="";$("planForecast").textContent="";
 if(p){
  const colors={Empty:"#354b57",Wall:"#637584",Food:"#90c96d",Water:"#3479a4",Hazard:"#a34f53"};
  p.memory.forEach((t,i)=>{if(t==null)return;const k=typeof t==="object"?"Food":t;ctx.fillStyle=colors[k]||"#354b57";ctx.fillRect((i%w)*cell+1,Math.floor(i/w)*cell+1,cell-2,cell-2);});
  const plan=p.plan;
  if(plan){
   const goalNames={Food:"пища",Water:"вода",Rest:"отдых",Explore:"разведка"};
   $("planInfo").textContent=(s.planning?"":"Сохранённый план · ")+ "Потребность: "+(goalNames[p.goal]||"—")+" · подцель: "+goalNames[plan.goal]+" ("+plan.target.x+", "+plan.target.y+") · намерение: "+actionNames[plan.intention]+" · шагов: "+plan.estimated_steps;
   ctx.strokeStyle="#f0b968";ctx.lineWidth=3;ctx.beginPath();
   plan.route.forEach((q,i)=>{const x=(q.x+.5)*cell,y=(q.y+.5)*cell;if(i===0)ctx.moveTo(x,y);else ctx.lineTo(x,y);});ctx.stroke();
   ctx.strokeRect(plan.target.x*cell+3,plan.target.y*cell+3,cell-6,cell-6);
   $("planForecast").textContent="Оценка на момент построения плана: при движении без задержек энергия "+plan.predicted_energy+", вода "+plan.predicted_water+" из 1000. План последнего такта, не прогноз гарантированного результата.";
  }
  $("planStats").textContent="Известно клеток: "+p.memory.filter(t=>t!==null).length+" / "+(w*h)+" · исполнено намерений: "+p.matched+" · не выбрано СУТ: "+p.deferred+" · неудачно: "+p.failed;
 }
 const pos=s.position;ctx.fillStyle="#e1faff";ctx.beginPath();ctx.arc((pos.x+.5)*cell,(pos.y+.5)*cell,cell*.25,0,Math.PI*2);ctx.fill();
 const trace=s.decisions||[],box=$("decisionTrace");box.replaceChildren();
 $("decisionCoverage").textContent=trace.length?"Сохранено "+trace.length+" последних тактов (с "+trace[0].tick+"). Показано 30.":"История решений ещё не собиралась.";
 for(const d of trace.slice(-30).reverse()){
  const line=document.createElement("div");line.className="decisionRow";line.textContent=d.tick+" · "+(d.selected==null?"нет победителя":"#"+d.selected)+" · "+(d.intention?"план: "+actionNames[d.intention]+" → ":"")+actionNames[d.action]+" · "+JSON.stringify(d.effect)+" · ("+d.position.x+", "+d.position.y+")";box.append(line);
 }
}
function renderStats(s){
 const t=s.stats,body=$("actions");body.replaceChildren();
 $("statCoverage").textContent=t?"Учёт с такта "+t.from_tick+" · наблюдалось "+(s.tick-t.from_tick)+" тактов":"Для этого сохранения статистика действий не собиралась";
 if(!t){$("statSummary").textContent="Нет данных";return;}
 const visited=t.visits.filter(v=>v>0).length;
 $("statSummary").textContent="Без эффектора: "+t.thought_ticks+" · перемещений: "+t.moves+" · клеток: "+visited+" · пищи: "+t.food+" · воды: "+t.water;
 Object.values(actionNames).forEach((a,i)=>{const row=document.createElement("tr");for(const v of [a,t.attempts[i],t.successes[i],t.attempts[i]-t.successes[i]]){const td=document.createElement("td");td.textContent=v;row.append(td);}body.append(row);});
}
async function refreshArchives(){
 try{const r=await fetch("/api/archives");if(!r.ok)throw Error("HTTP "+r.status);const rows=await r.json();archiveRows=rows;const box=$("archives");box.replaceChildren();$("archiveStatus").textContent="Архивов: "+rows.length+" · длительность жизни в тактах";
 const max=rows.reduce((m,v)=>Math.max(m,v.age),1);for(const row of rows){const a=document.createElement("a");a.className="archiveRow";a.href="/#archive="+encodeURIComponent(row.id);a.target="_blank";a.rel="noopener";const label=document.createElement("span");label.textContent="Э"+(row.experiment??0)+" / П"+row.generation+(row.manual?" · снимок":"");const track=document.createElement("span");track.className="track";const fill=document.createElement("span");fill.className="fill";fill.style.display="block";fill.style.width=(row.age/max*100)+"%";track.append(fill);const age=document.createElement("span");age.textContent=row.age.toLocaleString("ru-RU");a.append(label,track,age);box.append(a);}
 }catch(e){$("archiveStatus").textContent="Ошибка архива: "+e.message;}
}
function readTopology(){return {models:Number($("initialModels").value),reserve:Number($("initialReserve").value),max_edges:Number($("initialEdges").value),seed:Number($("initialSeed").value)};}
function topologyPreview(){
 const t=readTopology(),extra=t.models-38,total=t.models+t.reserve,links=25+3*extra+(extra>1?extra:0);
 const valid=Object.values(t).every(Number.isSafeInteger)&&t.models>=38&&t.reserve>=0&&total<=4096&&t.max_edges>=links&&t.max_edges<=20000&&t.seed>=0&&t.seed<=4294967295;
 $("initialPreview").textContent="Всего "+total+" узлов · начальных связей "+links+" · "+(valid?"конфигурация допустима":"проверьте ограничения");
 const fork=!!$("experimentSource").value;
 $("restart").disabled=(!fork&&!valid)||dialogLoading||(fork&&!dialogSource)||!state||state.running||readOnly||busy;
 return fork?!!dialogSource&&!dialogLoading:valid;
}
function setDialogOptions(s){
 $("optPlanning").checked=!!s.planning;
 $("optAssistance").value=Math.round((s.config?.planning_assistance??1)*100);
 $("optBalanced").checked=!!s.balanced_attention;$("optOutcome").checked=!!s.outcome_learning;
 $("optPlasticity").checked=!!s.learning;$("optRenewable").checked=!!s.renewable;
 $("optAuto").checked=!!s.auto_offspring;$("optPenalty").checked=s.auto_penalty!==false;
 $("optRecording").checked=!!s.recording;$("optSpeed").value=s.speed||state?.speed||100;
}
function readOptions(){return {planning:$("optPlanning").checked,planning_assistance:Number($("optAssistance").value)/100,
 balanced_attention:$("optBalanced").checked,outcome_learning:$("optOutcome").checked,plasticity:$("optPlasticity").checked,
 renewable:$("optRenewable").checked,auto_offspring:$("optAuto").checked,auto_penalty:$("optPenalty").checked,
 recording:$("optRecording").checked,speed:Number($("optSpeed").value)};}
async function selectSource(){
 const rev=++dialogRevision,id=$("experimentSource").value;dialogSource=null;dialogLoading=!!id;
 $("topologyFields").hidden=!!id;$("topologyFields").disabled=!!id;$("newbornLabel").hidden=!id;
 $("dialogError").textContent="";$("sourceInfo").textContent=id?"Загрузка архива…":"Новая сеть без приобретённых знаний.";
 if(!id){setDialogOptions(state);$("optRecording").checked=true;dialogLoading=false;topologyPreview();return;}
 topologyPreview();
 try{const r=await fetch("/api/archive/"+encodeURIComponent(id));const v=await r.json();if(!r.ok)throw Error(v.error);if(rev!==dialogRevision)return;
 dialogSource=v;$("branchNewborn").checked=!v.vitals.health;$("branchNewborn").disabled=!v.vitals.health;
 setDialogOptions(v);$("sourceInfo").textContent="Э"+v.experiment+" / П"+v.generation+" · "+v.tick+" тактов · "+v.nodes.length+" узлов / "+v.edges.length+" связей · "+(v.vitals.health?"жив":"погиб; только новое рождение");
 }catch(e){if(rev===dialogRevision)$("dialogError").textContent=e.message;}finally{if(rev===dialogRevision){dialogLoading=false;topologyPreview();}}
}
async function openExperiment(id=""){
 if(!state||readOnly||state.running||$("experimentDialog").open||openingDialog)return;
 openingDialog=true;
 $("dialogError").textContent="";const t=state.initial_topology;
 $("initialModels").value=t?.models??38;$("initialReserve").value=t?.reserve??362;
 $("initialEdges").value=t?.max_edges??2000;$("initialSeed").value=t?.seed??42;
 await refreshArchives();const select=$("experimentSource");select.replaceChildren(new Option("Чистая сеть",""));
 for(const row of archiveRows)select.add(new Option("Э"+row.experiment+" / П"+row.generation+" · "+row.age+" тактов"+(row.manual?" · снимок":""),row.id));
 if(id&&archiveRows.some(row=>row.id===id))select.value=id;
 if(id&&!archiveRows.some(row=>row.id===id)){$("message").textContent="Архив не найден.";openingDialog=false;return;}
 if(!state.running){$("experimentDialog").showModal();await selectSource();}
 openingDialog=false;
}
function renderSetup(s){
 const t=s.initial_topology;
 $("topologyInfo").textContent="Сейчас: "+s.nodes.length+" узлов, "+s.edges.length+" / "+s.max_edges+" связей. "+(t?"При старте: "+t.models+" моделей + "+t.reserve+" резерва, seed "+t.seed:"Историческая конфигурация не записана")+(s.branch?" · ветка из Э"+s.branch.experiment+"/П"+s.branch.generation+" @ "+s.branch.tick:"");
 $("node").max=s.nodes.length-1;
 if(Number($("node").value)>=s.nodes.length)$("node").value=0;
 $("recording").checked=!!s.recording;$("recording").disabled=s.running||readOnly;
 $("exportAgent").href="/api/export/agent"+(readOnly?"/"+encodeURIComponent(archiveId):"");
 for(const link of document.querySelectorAll(".pausedExport")){link.setAttribute("aria-disabled",String(s.running||readOnly));}
 if(readOnly){document.querySelector(".setupGrid").hidden=true;$("forkArchive").hidden=false;return;}
 const id=s.experiment??0;
 if(setupExperiment!==id){setupExperiment=id;$("expandTotal").value=s.nodes.length;$("expandEdges").value=s.max_edges;$("speed").value=s.speed;}
 $("expandTotal").min=s.nodes.length;$("expandEdges").min=s.edges.length;
 $("expand").disabled=s.running;$("archiveNow").disabled=s.running;$("newExperiment").disabled=s.running;
 if($("experimentDialog").open)topologyPreview();
 if(initialFork&&!forkOpened){if(s.running){$("message").textContent="Поставьте текущий эксперимент на паузу, чтобы создать ветку.";}else{forkOpened=true;openExperiment(initialFork);}}
}
function render(s){state=s;$("tick").textContent=s.tick.toLocaleString("ru-RU");$("active").textContent=s.nodes.filter(n=>n.activity>.01).length;$("growth").textContent=s.nodes.filter(n=>role(n)==="Association").length+" / "+s.nodes.filter(n=>role(n)==="Reserve").length;$("edges").textContent=s.edges.length;$("state").textContent=s.running?"● Выполняется":s.vitals.health?"Ⅱ Пауза":"Агент погиб";$("position").textContent="Клетка "+s.position.x+", "+s.position.y;
 $("saved").textContent=s.status+(s.dirty?" · есть несохранённые изменения":"");$("outcomeLearning").checked=!!s.outcome_learning;$("outcomeLearning").disabled=s.running;$("balanced").checked=!!s.balanced_attention;$("balanced").disabled=s.running;$("learning").checked=s.learning;$("learning").disabled=s.running;document.querySelector('[data-cmd="step"]').disabled=s.running||!s.vitals.health;document.querySelector('[data-cmd="run"]').disabled=s.running||(!s.vitals.health&&!s.auto_offspring);$("tile").disabled=s.running;
 const v=$("vitals");v.replaceChildren();for(const [k,label,color] of [["energy","Энергия","#93d77c"],["hydration","Вода","#5bb7ef"],["stamina","Выносливость","#aab8c5"],["health","Здоровье","#f18a86"]])bar(v,label,s.vitals[k]/1000,color);
 const g=$("groups");g.replaceChildren();for(let i=0;i<4;i++)bar(g,groups[i],(s.last?.transition.group_scores??s.last?.transition.group_means)?.[i]||0,palette[i]);
 const t=s.last?.transition;$("decision").textContent=t?"Выбор: "+(t.selected==null?"нет":name(s.nodes[t.selected],t.selected))+" · действие: "+(actionNames[s.last.outcome.action]||"—")+" · "+JSON.stringify(s.last.outcome.effect):"Ожидание первого такта";
 const events=$("events"),log=[...s.events].reverse().join("\n");if(events.value!==log&&document.activeElement!==events)events.value=log;
 $("generation").textContent="Эксперимент "+(s.experiment??0)+" · поколение "+(s.generation??0);
 $("parentInfo").textContent=s.parent?"Родитель: "+s.parent.age+" тактов · "+s.parent.causes.join(", ")+" · "+s.parent.penalty.join("; "):"Первый агент";
 $("deathCause").textContent=s.vitals.health?"":("Причина гибели: "+(s.death_causes?.join(", ")||"не установлена"));
 $("offspring").disabled=s.running||s.vitals.health>0;
 $("autoOffspring").checked=!!s.auto_offspring;$("penalize").checked=s.auto_penalty!==false;$("renewable").checked=!!s.renewable;$("renewable").disabled=s.running;
 if(readOnly){$("state").textContent="Архив · только чтение";$("liveLink").hidden=false;document.querySelector("nav").hidden=true;for(const id of ["offspring","autoOffspring","penalize","renewable","balanced","outcomeLearning","learning","tile"]){$(id).disabled=true;}}
 renderStats(s);renderPlanner(s);
 const identity=(s.experiment??0)+":"+s.generation;
 if(!readOnly&&archiveGeneration!==identity){archiveGeneration=identity;refreshArchives();}
 renderSetup(s);
 drawWorld();graph();history();growthChart();
}
async function cmd(obj){if(busy||closed||readOnly)return false;busy=true;try{while(polling)await new Promise(r=>setTimeout(r,25));const r=await fetch("/api/command",{method:"POST",headers:{"Content-Type":"application/json","X-MOD-Lab":"1"},body:JSON.stringify(obj)});const s=await r.json();if(!r.ok)throw Error(s.error);render(s);if(["archive","restart","fork"].includes(obj.cmd))refreshArchives();if(obj.cmd==="expand"){$("expandTotal").value=s.nodes.length;$("expandEdges").value=s.max_edges;}$("message").textContent="";if(obj.cmd==="shutdown"){closed=true;$("message").textContent="Сохранено. Приложение завершено.";$("state").textContent="Остановлено";}return true;}catch(e){$("message").textContent=e.message;if($("experimentDialog").open)$("dialogError").textContent=e.message;return false;}finally{busy=false;if($("experimentDialog").open)topologyPreview();}}
async function poll(){if(!busy&&!closed){polling=true;try{const r=await fetch("/api/state");if(!r.ok)throw Error("HTTP "+r.status);render(await r.json());}catch(e){$("message").textContent="Нет связи: "+e.message;}finally{polling=false;}}if(!closed)setTimeout(poll,500);}
document.querySelectorAll("[data-cmd]").forEach(b=>b.onclick=()=>cmd({cmd:b.dataset.cmd}));
$("copyEvents").onclick=async()=>{if(!state)return;const log=[...state.events].reverse().join("\n");try{await navigator.clipboard.writeText(log);$("message").textContent="Журнал скопирован";}catch(e){const box=$("events");box.value=log;box.focus();box.select();$("message").textContent="Журнал выделен — нажми Ctrl+C";}};
$("offspring").onclick=()=>{if(state&&!state.vitals.health&&confirm("Сохранить родителя в архиве и создать нового агента с унаследованной сетью?"))cmd({cmd:"offspring",penalize:$("penalize").checked});};
$("heatmap").onchange=()=>{if(state)drawWorld();};
$("refreshArchives").onclick=refreshArchives;
for(const id of ["initialModels","initialReserve","initialEdges","initialSeed"])$(id).oninput=topologyPreview;
$("expand").onclick=()=>cmd({cmd:"expand",total:Number($("expandTotal").value),max_edges:Number($("expandEdges").value)});
$("archiveNow").onclick=()=>cmd({cmd:"archive"});
$("newExperiment").onclick=()=>openExperiment();
$("forkArchive").onclick=()=>{location.href="/#fork="+encodeURIComponent(archiveId);location.reload();};
$("experimentSource").onchange=selectSource;
$("closeDialog").onclick=$("cancelDialog").onclick=()=>$("experimentDialog").close();
$("experimentForm").onsubmit=async e=>{e.preventDefault();if(!topologyPreview()||busy)return;
 const id=$("experimentSource").value,options=readOptions();
 const obj=id?{cmd:"fork",id,newborn:$("branchNewborn").checked,options}:{cmd:"restart",...readTopology(),options};
 if(await cmd(obj))$("experimentDialog").close();
};
$("recording").onchange=()=>cmd({cmd:"recording",enabled:$("recording").checked});
$("applyAssistance").onclick=()=>cmd({cmd:"assistance",value:Number($("assistance").value)/100});
for(const link of document.querySelectorAll(".pausedExport"))link.onclick=e=>{if(!state||state.running||readOnly){e.preventDefault();$("message").textContent="Сначала поставьте текущий эксперимент на паузу.";}};

$("autoOffspring").onchange=$("penalize").onchange=()=>cmd({cmd:"auto_offspring",enabled:$("autoOffspring").checked,penalize:$("penalize").checked});
$("renewable").onchange=()=>cmd({cmd:"renewable",enabled:$("renewable").checked});
$("speedApply").onclick=()=>cmd({cmd:"speed",value:Number($("speed").value)});
$("planning").onchange=()=>cmd({cmd:"planning",enabled:$("planning").checked});
$("outcomeLearning").onchange=()=>cmd({cmd:"outcome_learning",enabled:$("outcomeLearning").checked});
$("balanced").onchange=()=>cmd({cmd:"attention",balanced:$("balanced").checked});
$("learning").onchange=()=>cmd({cmd:"learning",enabled:$("learning").checked});
$("node").oninput=()=>{if(state)graph();};$("reserve").onchange=()=>{if(state)graph();};
$("graph").onclick=e=>{if(!state)return;const c=$("graph"),r=c.getBoundingClientRect(),x=(e.clientX-r.left)*c.width/r.width,y=(e.clientY-r.top)*c.height/r.height;let best=-1,dist=100;points.forEach((p,i)=>{if(!p)return;const d=(p.x-x)**2+(p.y-y)**2;if(d<dist){dist=d;best=i;}});if(best>=0){$("node").value=best;graph();}};
$("world").onclick=e=>{if(!state)return;const r=$("world").getBoundingClientRect(),[w,h]=state.dimensions,x=Math.floor((e.clientX-r.left)*w/r.width),y=Math.floor((e.clientY-r.top)*h/r.height);if(x<0||y<0||x>=w||y>=h)return;$("cell").textContent=x+","+y+": "+JSON.stringify(state.tiles[y*w+x]);const t=$("tile").value;if(t&&!state.running&&!readOnly)cmd({cmd:"tile",x,y,tile:t==="Food"?{Food:1000}:t});};
if(readOnly){
 document.querySelector("nav").hidden=true;$("liveLink").hidden=false;
 fetch("/api/archive/"+encodeURIComponent(archiveId)).then(async r=>{const s=await r.json();if(!r.ok)throw Error(s.error);render(s);}).catch(e=>{$("message").textContent="Архив недоступен: "+e.message;});
 refreshArchives();
}else{poll();}
