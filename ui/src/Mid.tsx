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
const chapters=[
  ["01  /  Daily routine","Check your assignments at the start of each shift. Finish a task, raise the MID with Tab and press E to confirm. Only confirmed work counts."],
  ["02  /  Identification","Suits change each day. Aim at the number on a colleague's back and press F to record it. Only one number can be stored. A suit does not prove identity."],
  ["03  /  The doppelganger","It can look like a colleague. Watch what people do. Hold Q, point to a gesture and release Q to communicate. Stay together."],
  ["04  /  The serum","Fill four flasks as a team. Combine them in the centrifuge, then load the injector. A wrong injection can kill an employee."],
  ["05  /  Return protocol","Return to the barracks by 21:00. Each late employee adds 5 penalty points. At 100 the base is destroyed."],
];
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

type Props={work:WorkState;day:DayState;doppelganger:boolean;power:string;balance:number|null};
export function Mid({work:w,day:d,doppelganger:dp,power,balance}:Props){
 const [page,set]=useState(0),[index,select]=useState(0),[chapter,read]=useState(0),[volume,level]=useState(70);
 const task=w.tasks[index]??w.tasks[0];
 const personal=!dp&&w.quota>0;
 useEffect(()=>{
   const off=on("sound.state",s=>level(s.percent));emit("sound.volume",{change:0});
   const keys=on("keyDown",k=>{
     if(k.repeat)return;
     if(k.code==="Escape")set(p=>p===5?0:p>5?5:5);
     if(k.code==="ArrowRight"||k.code==="ArrowLeft")set(p=>(Math.min(p,4)+(k.code==="ArrowRight"?1:4))%5);
     if(k.code==="ArrowUp"||k.code==="ArrowDown"){
       const delta=k.code==="ArrowDown"?1:-1;
       if(page===4)read(n=>(n+delta+chapters.length)%chapters.length);
       if(page===0&&w.tasks.length)select(n=>(n+delta+w.tasks.length)%w.tasks.length);
     }
   });return ()=>{keys();off()};
 },[page,w.tasks.length]);
 const hint=w.hint||"";
 const back=<Key name="Back to menu" hit={()=>set(5)}/>;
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
   case 4:return <><node style={{...column,width:436}}>{chapters.map(([name],i)=><Key key={name} name={name} wide active={i===chapter} hit={()=>read(i)}/>)}</node>
    <node style={card}><T color={green} value="EMPLOYEE HANDBOOK"/><T size={28} value={chapters[chapter][0]}/><T value={chapters[chapter][1]}/></node></>;
   case 5:return <node style={card}><T value="SYSTEM  /  Shift continues" color={green}/><Key name="Settings" hit={()=>set(6)}/><Key name="Disconnect" hit={()=>set(7)}/><Key name="Return to tasks" hit={()=>set(0)}/></node>;
   case 6:return <node style={card}><T value="SETTINGS" color={green}/><Metric name="Volume" n={volume} max={100}/><node style={row}><Key name="- 10" hit={()=>emit("sound.volume",{change:-1})}/><Key name="+ 10" hit={()=>emit("sound.volume",{change:1})}/></node>{back}</node>;
   case 7:return <node style={card}><T value="Leave this session?" color={warning}/><Key name="Stay connected" active hit={()=>set(0)}/><Key name="Disconnect now" hit={()=>emit("lobby.action",{action:"leave"})}/></node>;
   default:return dp?<node style={card}><T color={green} value="PRIVATE  /  DIRECTIVE"/><T value={power||"Blend in with the employees."}/><T value="One thing at a time. 45 s maximum, then a 20 s pause."/></node>:
    task?<><node style={{...column,width:436}}>{w.tasks.map((t,i)=><Key key={t.title+i} wide active={t===task} name={t.title+"   /   "+states[t.state]} hit={()=>select(i)}/>)}</node>
    <node style={card}><T color={green} value={"TASK  0"+(w.tasks.indexOf(task)+1)+"   /   +"+task.points}/><T value={task.title} size={32}/>
    <T value={task.state==="confirmed"?"Work confirmed.":task.state==="done"?"Work complete. Confirm with E.":task.step}/>
    {d.day===1?<T size={20} color={warning} value="All three tasks are compulsory. +10 penalty for each missed."/>:null}</node></>:
    <node style={card}><T value={d.day===7?"Final day. Stay together and run.":"No assigned tasks."}/></node>;
   }
 }
 return <surface target="mid.local"><node style={frame}>
  <node style={row}><T size={30} color={green} value="///  MID    /    LAB SYSTEMS"/><T size={30} value={"DAY "+d.day+"    "+d.time}/><Key active={page>=5} name="ESC   MENU" hit={()=>set(page===5?0:5)}/></node>
  <node style={row}>{tabs.map((name,i)=><Key key={name} name={name} active={page===i} hit={()=>set(i)}/>)}</node>
  <node style={{...row,justifyContent:"center",gap:22}}>{content()}</node>
  <node style={column}>
    {w.torn||d.repair>=0?<T size={21} color={warning} value={(w.torn?"SUIT TORN   ":"")+(d.repair>=0?"POWER OFF   /   Repair "+d.repair+"%":"")}/>:null}
    {hint?<T value={hint} color={green} size={22}/>:null}
    <node style={row}><T size={21} color={soft} value={(personal?"You "+w.points+"/"+w.quota+"    ":"")+(d.quota?"Team "+d.points+"/"+d.quota+"    ":"")+"Penalty "+d.fine+"/100"}/><T size={21} color={green} value="TAB   LOWER"/></node>
  </node>
 </node></surface>
}
