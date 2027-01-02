import { useState, useEffect } from "react";
import type { BevyStyle } from "bevy-react/jsx";
import { emit, on, type DayState, type WorkState, type SpectatorState } from "./bevy";

const green = "#69ff9c", white = "#e1ffea", soft = "#a0dfaf", edge = "#318653", warning = "#ffbc70";
const row: BevyStyle = {flexDirection:"row",alignItems:"center",justifyContent:"spaceBetween",gap:10};
const column: BevyStyle = {flexDirection:"column",gap:10};
const frame: BevyStyle = {...column,width:"100%",height:"100%",padding:24,border:2,borderColor:green,
  backgroundColor:"rgba(0, 27, 14, 0.90)",justifyContent:"spaceBetween"};
const card: BevyStyle = {...column,width:490,padding:18,backgroundColor:"rgba(3, 64, 34, 0.72)",gap:16};
const tabs=["Tasks","Shift","Serum","Suit","Handbook"];
const employeeLessons=[
  {title:"Movement",keys:["W","A","S","D","SHIFT"],cue:"LOOK  /  MOVE  /  RUN",body:"Look around with the mouse. Move with WASD; hold Shift to run. Tab raises or lowers your personal MID."},
  {title:"Objects & tools",keys:["E","1","2","3","G"],cue:"AIM  >  PICK UP  >  DROP",body:"Aim at an item or station and press E. Hold E when a progress bar appears. Select an inventory slot with 1–3; G puts the selected item down."},
  {title:"Daily assignments",keys:["TAB","E"],cue:"ASSIGNED  >  READY  >  FILED",body:"Open Tasks to find your assignments and their instructions. Finish the work correctly, raise the MID and press E to file it. Only filed work counts."},
  {title:"Shift & quota",keys:["09:00","21:00"],cue:"CLOCK  /  QUOTA  /  PENALTY",body:"Day 1 has compulsory maintenance. Later shifts require team quota. Return to the barracks by 21:00. Every late employee adds 5 penalty points; at 100 the base is destroyed."},
  {title:"Identification",keys:["Q","F"],cue:"GESTURE  /  RECORD SUIT",body:"Hold Q, choose a gesture and release Q. Look at a colleague's back number and press F to record it. Stay close until recorded. Suits change daily; a number is not proof of identity."},
  {title:"Containment & serum",keys:["E","TAB"],cue:"RESEARCH  >  MIX  >  INJECT",body:"The creature can look like a colleague. Fill four serum flasks as a team, combine them in the centrifuge and load the injector. A wrong injection can kill an employee."},
];
const privateLessons=[
  {title:"Blend in",keys:["WASD","Q","TAB"],cue:"OBSERVE  /  IMITATE",body:"You look like an employee. Copy their movement, gestures and routine. Your MID shows private directives instead of assigned work. Do not reveal your role."},
  {title:"Sabotage",keys:["E","G"],cue:"MOVE  >  HIDE  >  WAIT",body:"From day 3, move loose parcels and canisters. One item at a time: carry for up to 45 seconds, then wait 20 seconds. Day 4 unlocks crates and unfinished trays."},
  {title:"Escalation",keys:["E"],cue:"DAY 5  /  DAY 6",body:"Day 5 unlocks breaking samples and spilling serum. On day 6, hold E at a generator once to cut the electricity. Your Tasks tab lists today's unlocked powers."},
  {title:"Final shift",keys:["E"],cue:"DAY 7  /  HUNT",body:"The final day unlocks attacks after the truce. The first strike tears a suit; another takes the employee out. Prevent the remaining employees from escaping."},
];
export type TrainingProgress={employee:number[];doppelganger:number[]};
export const initialTraining:TrainingProgress={employee:[],doppelganger:[]};
export function trainingPending(progress:TrainingProgress,dp:boolean){
  return dp?progress.doppelganger.length<privateLessons.length:progress.employee.length<employeeLessons.length;
}
const states:Record<string,string>={assigned:"Assigned",progress:"Active",done:"Ready",confirmed:"Filed"};
function T({value,size=24,color=white}:{value:string;size?:number;color?:string}){
  return <text style={{fontSize:size,color}}>{value}</text>
}
function Key({name,hit,active=false,wide=false}:{name:string;hit:()=>void;active?:boolean;wide?:boolean}){
  return <button onClick={hit} style={{width:wide?"100%":"auto",padding:{horizontal:15,vertical:10},border:1,
    borderColor:active?green:edge,backgroundColor:active?green:"#083622",justifyContent:"center"}}>
    <T value={name} size={23} color={active?"#002312":white}/></button>
}
function Metric({name,n,max}:{name:string;n:number;max:number}){
 return <node style={column}><node style={row}><T value={name}/><T color={green} value={n+" / "+max}/></node>
  <node style={{height:9,backgroundColor:"#215035"}}><node style={{height:9,width:Math.min(100,n*100/max)+"%",backgroundColor:green}}/></node></node>
}
/** The dev host's read-only MID, independent of the employee's private data. */
export function DebugMid({inspection:s}:{inspection:SpectatorState}) {
  const [index,select]=useState(0);
  useEffect(()=>select(0),[s.target]);
  const task=s.tasks[index]??s.tasks[0];
  return <surface target="mid.local"><node style={frame}>
    <node style={row}><T size={30} color={warning} value="DEV / SPECTATOR TASKS"/><T size={22} color={green} value="READ ONLY"/></node>
    <T size={27} value={s.target|| (s.pending?"Requesting tasks…":"No player or bot within 3 m")}/>
    {task?<node style={{...row,justifyContent:"center",gap:22}}>
      <node style={{...column,width:436}}>{s.tasks.map((t,i)=><Key key={t.title+i} wide active={t===task} name={t.title+" / "+states[t.state]} hit={()=>select(i)}/>)}</node>
      <node style={card}><T value={task.title} size={30}/><T value={states[task.state]+" / +"+task.points} color={green}/><T value={task.step}/></node>
    </node>:<node style={{...card,width:"100%"}}><T value={s.target?"No assigned tasks.":s.pending?"Waiting for server…":"Approach a character and open Tab again."}/></node>}
    <node style={row}><T size={21} color={soft} value="Server-authoritative assignments"/><T size={21} color={green} value="TAB / ESC: CLOSE"/></node>
  </node></surface>;
}

type Props={work:WorkState;day:DayState;doppelganger:boolean;power:string;balance:number|null;training:TrainingProgress;markRead:(dp:boolean,n:number)=>void};
export function Mid({work:w,day:d,doppelganger:dp,power,balance,training,markRead}:Props){
 const privatePage=dp?5:-1;
 const visibleTabs=dp?[...tabs,"Directive"]:tabs;
 const count=visibleTabs.length;
 const nextUnread=(isPrivate:boolean)=>{
   const seen=isPrivate?training.doppelganger:training.employee;
   const lessons=isPrivate?privateLessons:employeeLessons;
   const next=lessons.findIndex((_,i)=>!seen.includes(i));
   return next<0?0:next;
 };
 // Prototype: guide read state survives lowering the MID; persistent first-launch completion and a match gate follow after UX approval.
 const [page,set]=useState(()=>trainingPending(training,dp)?(dp?5:4):0);
 const [index,select]=useState(0),[chapter,read]=useState(()=>nextUnread(dp)),[volume,level]=useState(70);
 const task=w.tasks[index]??w.tasks[0];
 const personal=!dp&&w.quota>0;
 const menu=6,settings=7,disconnect=8;
 const isPrivate=page===privatePage&&dp;
 const isGuide=page===4||isPrivate;
 const lessons=isPrivate?privateLessons:employeeLessons;
 const seen=isPrivate?training.doppelganger:training.employee;
 const lessonIndex=Math.min(chapter,lessons.length-1);
 const lesson=lessons[lessonIndex];
 const complete=seen.length===lessons.length;
 const openPage=(p:number)=>{
   if(p<0||p>=count)return;
   set(p);
   if(p===4||p===privatePage)read(nextUnread(p===privatePage));
 };
 useEffect(()=>{
   set(p=>dp?p:p===5?4:p);
   read(nextUnread(dp));
 },[dp]);
 useEffect(()=>{
   const off=on("sound.state",s=>level(s.percent));emit("sound.volume",{change:0});
   return off;
 },[]);
 const advance=()=>{
   markRead(isPrivate,lessonIndex);
   if(lessonIndex+1<lessons.length)read(lessonIndex+1);
   else {
     const unread=lessons.findIndex((_,i)=>i!==lessonIndex&&!seen.includes(i));
     if(unread>=0)read(unread);
     else set(0);
   }
 };
 useEffect(()=>{
   const keys=on("keyDown",k=>{
     if(k.repeat)return;
     if(k.code==="Escape")set(p=>p===menu?0:menu);
     if(k.code==="ArrowRight"||k.code==="ArrowLeft"||k.key==="ArrowRight"||k.key==="ArrowLeft"){
       const right=k.code==="ArrowRight"||k.key==="ArrowRight";
       if(isGuide){if(right)advance();else read(n=>Math.max(0,n-1));}
       else openPage((Math.min(page,count-1)+(right?1:count-1))%count);
     }
     if(k.code==="ArrowUp"||k.code==="ArrowDown"){
       const delta=k.code==="ArrowDown"?1:-1;

       if(page===0&&w.tasks.length)select(n=>(n+delta+w.tasks.length)%w.tasks.length);
     }
     if(k.code==="Enter"&&isGuide)advance();
   });return keys;
 },[page,dp,w.tasks.length,chapter,training]);
 const hint=w.hint||"";
 const back=<Key name="Back to menu" hit={()=>set(menu)}/>;
 function content(){
   switch(page){
   case 1:return <node style={card}>
    {personal?<Metric name="Personal quota" n={w.points} max={w.quota}/>:null}
    {d.quota>0?<Metric name="Team quota" n={d.points} max={d.quota}/>:null}
    <Metric name="Penalty" n={d.fine} max={100}/>
    <T value="Return to the barracks by 21:00." color={soft}/></node>;
   case 2:return <node style={card}><T value="SERUM  /  SHARED" color={green}/>
    <Metric name="Flasks" n={w.flasks} max={4}/>
    <node style={row}>{[1,2,3,4].map(n=><node key={n} style={{width:102,padding:11,border:1,borderColor:edge,backgroundColor:w.flasks>=n?"#118142":"#022015"}}><T value={"0"+n}/></node>)}</node>
    <T value={w.chain||"No active serum instruction."}/></node>;
   case 3:return <node style={card}><T value="CURRENT SUIT" color={green}/><T size={35} value={w.number||"---"}/>
    <T value="RECORDED  /  F" color={green}/><T size={33} value={w.noted||"None"}/>
    <T color={soft} value={"Balance at shift start: "+(balance===null?"--":balance)+" LF"}/></node>;
   case 4:
   case 5:
    if(page===5&&!dp)return null;
    return <node style={{...column,width:"100%",gap:8}}>
      <node style={{...row,padding:{horizontal:4,vertical:2}}}>
        <T color={isPrivate?warning:green} size={20} value={isPrivate?"RESTRICTED  /  DOPPELGANGER":"LAB SYSTEMS  /  EMPLOYEE HANDBOOK"}/>
        <T size={20} color={soft} value={complete?"COMPLETE":("READ "+seen.length+" / "+lessons.length)}/>
      </node>
      <node style={{...card,width:"100%",gap:9,padding:15,border:1,borderColor:isPrivate?warning:edge}}>
        <T size={32} color={white} value={("0"+(lessonIndex+1))+"  /  "+lesson.title}/>
        <node style={{...column,height:172,padding:12,border:1,borderColor:edge,backgroundColor:"#031c11",justifyContent:"spaceBetween",gap:6}}>
          <node style={row}><T size={19} color={soft} value="DEMONSTRATION"/><T size={19} color={soft} value="VIDEO PLACEHOLDER"/></node>
          <node style={{...row,justifyContent:"center",gap:12}}>{lesson.keys.map(k=><node key={k} style={{padding:{horizontal:19,vertical:12},border:1,borderColor:green,backgroundColor:"#083622"}}><T size={29} color={green} value={k}/></node>)}</node>
          <node style={{...row,justifyContent:"center"}}><T size={22} color={soft} value={lesson.cue}/></node>
        </node>
        <T size={24} value={lesson.body}/>
      </node>
      <node style={{...row,padding:{horizontal:2,vertical:1}}}>
        <Key name="<  PREV" hit={()=>read(n=>Math.max(0,n-1))}/>
        <node style={{...column,alignItems:"center",gap:4}}><T size={20} color={green} value={"LESSON "+(lessonIndex+1)+" / "+lessons.length}/><node style={{...row,gap:6}}>{lessons.map((_,i)=><node key={i} style={{width:24,height:5,backgroundColor:i===lessonIndex?green:seen.includes(i)?"#318653":"#175134"}}/>)}</node></node>
        <Key active name={lessonIndex===lessons.length-1?"FINISH  >":"NEXT  >"} hit={advance}/>
      </node>
    </node>;
   case 6:return <node style={card}><T value="SYSTEM  /  Shift continues" color={green}/><Key name="Settings" hit={()=>set(settings)}/><Key name="Disconnect" hit={()=>set(disconnect)}/><Key name="Return to tasks" hit={()=>set(0)}/></node>;
   case 7:return <node style={card}><T value="SETTINGS" color={green}/><Metric name="Volume" n={volume} max={100}/><node style={row}><Key name="- 10" hit={()=>emit("sound.volume",{change:-1})}/><Key name="+ 10" hit={()=>emit("sound.volume",{change:1})}/></node>{back}</node>;
   case 8:return <node style={card}><T value="Leave this session?" color={warning}/><Key name="Stay connected" active hit={()=>set(0)}/><Key name="Disconnect now" hit={()=>emit("lobby.action",{action:"leave"})}/></node>;
   default:return dp?<node style={card}><T color={green} value="PRIVATE  /  DIRECTIVE"/><T value={power||"Blend in with the employees."}/><T value="One thing at a time. 45 s maximum, then a 20 s pause."/></node>:
    task?<><node style={{...column,width:436}}>{w.tasks.map((t,i)=><Key key={t.title+i} wide active={t===task} name={t.title+"   /   "+states[t.state]} hit={()=>select(i)}/>)}</node>
    <node style={card}><T color={green} value={"TASK  0"+(w.tasks.indexOf(task)+1)+"   /   +"+task.points}/><T value={task.title} size={32}/>
    <T value={task.state==="confirmed"?"Work confirmed.":task.state==="done"?"Work complete. Confirm with E.":task.step}/>
    {d.day===1?<T size={20} color={warning} value="All three tasks are compulsory. +10 penalty for each missed."/>:null}</node></>:
    <node style={card}><T value={d.day===7?"Final day. Stay together and run.":"No assigned tasks."}/></node>;
   }
 }
 return <surface target="mid.local"><node style={frame}>
  <node style={row}><T size={30} color={green} value="///  MID    /    LAB SYSTEMS"/><T size={30} value={"DAY "+d.day+"    "+d.time}/><Key active={page>=menu} name="ESC MENU" hit={()=>set(page===menu?0:menu)}/></node>
  <node style={row}>{visibleTabs.map((name,i)=><Key key={name} name={name} active={page===i} hit={()=>openPage(i)}/>)}</node>
  <node style={{...row,justifyContent:"center",gap:22}}>{content()}</node>
  {isGuide?null:<node style={column}>
    {w.torn||d.repair>=0?<T size={21} color={warning} value={(w.torn?"SUIT TORN   ":"")+(d.repair>=0?"POWER OFF   /   Repair "+d.repair+"%":"")}/>:null}
    {hint?<T value={hint} color={green} size={22}/>:null}
    <node style={row}><T size={21} color={soft} value={(personal?"You "+w.points+"/"+w.quota+"    ":"")+(d.quota?"Team "+d.points+"/"+d.quota+"    ":"")+"Penalty "+d.fine+"/100"}/><T size={21} color={green} value="TAB   LOWER"/></node>
  </node>}
 </node></surface>
}
