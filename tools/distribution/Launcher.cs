using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Threading;
using System.Web.Script.Serialization;

sealed class Peer : IDisposable {
    public class Chunk {
        public int generation {get;set;}
        public int index {get;set;}
        public int[] cells {get;set;}
    }
    // Stage 3.9: the world description (walls, doors, spawn points) built from the map.
    public class World {
        public string digest {get;set;}
        public int slabs {get;set;}
        public int walls {get;set;}
        public int openings {get;set;}
        public int decor {get;set;}
        public int spawns {get;set;}
        public string Key(){return digest+" "+slabs+"/"+walls+"/"+openings+"/"+decor+"/"+spawns;}
    }
    // Protocol 3 (stage 3.4): the server's published map and each client's assembled result.
    public class MapReport {
        public int generation {get;set;}
        public int schema {get;set;}
        public string digest {get;set;}
        public string layout {get;set;}
        public Chunk[] chunks {get;set;}
        public World world {get;set;}
    }
    public class MapView {
        public string status {get;set;}
        public int generation {get;set;}
        public string digest {get;set;}
        public string layout {get;set;}
        public string error {get;set;}
        public World world {get;set;}
    }
    // Stage 3.9: window clients say which map their scene shows; not a visual check.
    public class SceneView {
        public int? generation {get;set;}
        public int items {get;set;}
    }
    public class Snapshot {
        public int me {get;set;}
        public int players {get;set;}
        public int? host {get;set;}
        public object state {get;set;}
        public Chunk[] chunks {get;set;}
        public MapView map {get;set;}
        public string role {get;set;}
        public string mode {get;set;}
        public SceneView scene {get;set;}
    }
    // Stage 4: CHARS (server) and BODY (bots) lines, ten a second; only the newest counts.
    public class Characters {
        public object[] players {get;set;}
        public object me {get;set;}
        public object[] others {get;set;}
        public int Count {get{return players!=null?players.Length:(others==null?0:others.Length)+(me==null?0:1);}}
    }
    readonly Process process;
    readonly StreamWriter log;
    readonly JavaScriptSerializer json = new JavaScriptSerializer();
    readonly string name;
    readonly object gate=new object();
    string failure;
    bool generated;
    public Chunk[] Map;
    public MapReport Report;
    public Snapshot View;
    Characters bodies;
    public Peer(string label,string exe,string args) {
        name=label;
        log=new StreamWriter(Path.Combine(Launcher.Dir,label+".log")){AutoFlush=true};
        var start = new ProcessStartInfo(Path.GetFullPath("game/"+exe+".exe"),args) {
            WorkingDirectory=Path.GetFullPath("game"), UseShellExecute=false, CreateNoWindow=true,
            RedirectStandardInput=true,RedirectStandardOutput=true,RedirectStandardError=true
        };
        process=new Process{StartInfo=start};
        process.OutputDataReceived+=(o,e)=>Line(e.Data);
        process.ErrorDataReceived+=(o,e)=>Line(e.Data);
        try {
            process.Start(); process.BeginOutputReadLine();process.BeginErrorReadLine();
            Launcher.Info(label+" started, PID "+process.Id);
        } catch {log.Dispose();throw;}
    }
    void Line(string line) {
        if(line==null)return;
        lock(gate) {
            try {
                if(line.StartsWith("CHARS {") || line.StartsWith("BODY {")) {
                    bodies=json.Deserialize<Characters>(line.Substring(line.IndexOf('{')));return;
                }
                if(line.StartsWith("SNAP ")) {
                    View=json.Deserialize<Snapshot>(line.Substring(5));
                    line="Lobby count="+View.players+" chunks="+View.chunks.Length;
                } else if(line.StartsWith("MAP [")) {
                    Map=json.Deserialize<Chunk[]>(line.Substring(4));line="Map chunks="+Map.Length;
                } else if(line.StartsWith("MAP {")) {
                    Report=json.Deserialize<MapReport>(line.Substring(4));
                    CheckDigest(Report);
                    Map=Report.chunks;line="Map generation="+Report.generation+" digest="+Report.digest+" chunks="+Map.Length;
                } else if(line.Contains("Map generated: 12 rooms, seed=")) generated=true;
                if(log.BaseStream.Length<4*1024*1024) log.WriteLine(DateTime.Now.ToString("HH:mm:ss.fff")+" "+line);
            } catch(Exception ex){failure="Logging or report error: "+ex.GetType().Name;}
        }
    }
    // Recomputes the server's map digest independently of the Rust code.
    static void CheckDigest(MapReport r) {
        var data=new List<byte>();
        data.AddRange(BitConverter.GetBytes((ushort)r.schema));
        data.Add(64);data.Add(16);data.AddRange(BitConverter.GetBytes((ushort)16));
        if(r.chunks==null || r.chunks.Length!=16)throw new IOException("Server map: expected 16 chunks");
        for(int i=0;i<16;i++) {
            var c=r.chunks[i];
            if(c.index!=i || c.generation!=r.generation || c.cells.Length!=256)throw new IOException("Server map: bad chunk "+i);
            foreach(var v in c.cells)data.Add(checked((byte)v));
        }
        for(int i=0;i+1<r.layout.Length;i+=2)data.Add(Convert.ToByte(r.layout.Substring(i,2),16));
        using(var sha=System.Security.Cryptography.SHA256.Create()) {
            string hex=string.Concat(sha.ComputeHash(data.ToArray()).Select(b=>b.ToString("x2")));
            if(hex!=r.digest)throw new IOException("Server map: digest mismatch");
        }
    }
    public bool Exited {get{return process.HasExited;}}
    public string Day {get{lock(gate){
        if(View==null)return "";
        if(View.state is string)return (string)View.state;
        var found=System.Text.RegularExpressions.Regex.Match(json.Serialize(View.state),@"""day"":(\d+)");
        return found.Success?"day "+found.Groups[1].Value:"";
    }}}
    public bool Playing {get{lock(gate)return View!=null && View.state as string!="Ended" && Match(View.state);}}
    public void Send(string line){process.StandardInput.WriteLine(line);process.StandardInput.Flush();}
    public void Wait(Func<bool> ready,int seconds,string label) {
        var timer=Stopwatch.StartNew();
        while(timer.Elapsed.TotalSeconds<seconds) {
            if(Exited)throw new IOException(name+" exited, code "+process.ExitCode+". See logs.");
            lock(gate){if(failure!=null)throw new IOException(failure);if(ready())return;}
            if(Launcher.Cancelled)throw new OperationCanceledException();
            Thread.Sleep(100);
        }
        throw new TimeoutException(name+": timeout: "+label);
    }
    public void Ready(){Wait(()=>generated && Map!=null && Map.Length==16,25,"server map");}
    // Any day of the week, or its results: which day it is belongs to the game, not the launcher.
    bool Match(object state){return state as string=="Ended" || json.Serialize(state).Contains("\"day\":");}
    public void State(int count,bool playing,bool graphical,Chunk[] reference,MapReport report) {
        Wait(()=>{
                if(View!=null && View.map!=null && View.map.status=="error")throw new IOException(name+": map error: "+View.map.error);
                return View!=null && View.players==count && View.chunks.Length==16 && (report==null || (View.map!=null && View.map.status=="ready")) &&
            (!graphical || report==null || (View.scene!=null && View.scene.generation==report.generation && View.scene.items>0)) &&
            (playing ? Match(View.state) && (graphical||View.role!=null) : View.state as string=="Lobby");},
            graphical ? 180 : 30,"players="+count+", "+(playing?"match":"lobby"));
        if(report!=null && (View.map.generation!=report.generation || View.map.digest!=report.digest || View.map.layout!=report.layout))
            throw new IOException(name+": map layout or digest mismatch");
        if(report!=null && (report.world==null || View.map.world==null || View.map.world.Key()!=report.world.Key()))
            throw new IOException(name+": world mismatch");
        for(int i=0;i<16;i++) {
            var chunk=View.chunks[i];
            if(chunk.index!=i || reference[i].index!=i || chunk.cells.Length!=256 || !chunk.cells.SequenceEqual(reference[i].cells))
                throw new IOException(name+": map mismatch");
        }
    }
    // Before protocol 8 the observer has no body: a full match has one less than players. After departures the
    // count may equal the players: the observer left. Never printed, it would tell who that was.
    public void Bodies(int least,int most) {
        Wait(()=>{int n=bodies==null?0:bodies.Count;return n>=least && n<=most;},15,"characters");
    }
    public void Close(string cmd) {
        if(!Exited)Send(cmd);
        if(!process.WaitForExit(10000)||process.ExitCode!=0)throw new IOException(name+" failed to stop");
    }
    public void Join(){while(!Exited && !Launcher.Cancelled)Thread.Sleep(200);if(Exited && process.ExitCode!=0)throw new IOException(name+" exited with code "+process.ExitCode);}
    public void Dispose(){
        try {
            if(!Exited && (name=="server"||name.StartsWith("bot"))) {
                try {Send(name=="server"?"exit":"leave");process.WaitForExit(2500);} catch(IOException){}
            }
            if(!Exited) {
                // Stage 3.10: close the game window itself. Process.MainWindowHandle may name winit's
                // visible, untitled "Winit Thread Event Target" helper instead, and the game ignores that.
                if(GameWindows.Close(process.Id)==0){process.Refresh();process.CloseMainWindow();}
                if(!process.WaitForExit(8000)) {
                    Launcher.Info(name+": forced stop after close timeout");
                    process.Kill();
                }
            }
            process.WaitForExit(); Launcher.Info(name+" exit="+process.ExitCode);
            if(process.ExitCode!=0)throw new IOException(name+" abnormal exit");
        } finally {process.Dispose(); log.Dispose();}
    }
}

// Stage 3.10: top-level game windows of a process (winit's class, titled), minimized or not.
static class GameWindows {
    delegate bool EnumProc(IntPtr hwnd,IntPtr data);
    [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f,IntPtr data);
    [System.Runtime.InteropServices.DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
    [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [System.Runtime.InteropServices.DllImport("user32.dll")] static extern int GetWindowTextLength(IntPtr hwnd);
    [System.Runtime.InteropServices.DllImport("user32.dll",CharSet=System.Runtime.InteropServices.CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd,System.Text.StringBuilder name,int size);
    [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr w,IntPtr l);
    const uint WM_CLOSE=0x0010;
    public static int Close(int pid) {
        int closed=0;
        EnumWindows((hwnd,data)=>{
            uint owner;GetWindowThreadProcessId(hwnd,out owner);
            if(owner!=(uint)pid || !IsWindowVisible(hwnd) || GetWindowTextLength(hwnd)==0)return true;
            var name=new System.Text.StringBuilder(64);GetClassName(hwnd,name,64);
            if(name.ToString()=="Window Class" && PostMessage(hwnd,WM_CLOSE,IntPtr.Zero,IntPtr.Zero))closed++;
            return true;
        },IntPtr.Zero);
        return closed;
    }
}

static class Launcher {
    public static string Dir;
    public static volatile bool Cancelled;
    // Protocol 8 (stage 7): the hidden role is a doppelganger with a body; older kits have an observer.
    static bool observer;
    // Protocol 10 (stage 9): a match is a week, unless the server is told otherwise.
    static bool weekly;
    static readonly List<Peer> Owned=new List<Peer>();
    public static void Info(string text) {
        Console.WriteLine(text);
        if(Dir!=null)File.AppendAllText(Path.Combine(Dir,"session.log"),DateTime.Now.ToString("s")+" "+text+Environment.NewLine);
    }
    static Peer Start(string name,string exe,string args) {
        var p=new Peer(name,exe,args);Owned.Add(p);return p;
    }
    static Peer Server(bool oneDay=false) {
        using(var probe=new UdpClient()) {probe.ExclusiveAddressUse=true;probe.Client.Bind(new IPEndPoint(IPAddress.Loopback,5000));}
        Peer server=Start("server","server","--loopback --report"+(weekly && oneDay?" --one-day":"")); server.Ready();
        Info("Ready: 127.0.0.1:5000");return server;
    }
    static void Check(List<Peer> clients,Peer server,int windows,bool playing,int total) {
        for(int i=0;i<clients.Count;i++) {
            clients[i].State(clients.Count,playing,i<windows,server.Map,server.Report);
            if(clients[i].View.host!=clients[0].View.me)throw new IOException("Host mismatch");
        }
        if(playing) {
            int least=observer?clients.Count-1:clients.Count, most=observer && clients.Count==total?total-1:clients.Count;
            // Protocol 9 (stage 8): in Model mode the AI has a body too; auto and eight stay in Human mode.
            if(clients[0].View.mode=="Model"){least++;most++;}
            server.Bodies(least,most);
            for(int i=windows;i<clients.Count;i++)clients[i].Bodies(least,most);
        }
        Info("Verified "+clients.Count+" client(s), 16 x 256 cells"+(server.Report!=null?", layout, digest, world"+(windows>0?", scene":""):"")+", "+(playing?"characters, match":"lobby"));
    }
    // Until ENTER. In every match the bots go about their work like people, also in a second one.
    // False: the player has closed the game window, which is no error.
    static bool Play(List<Peer> clients,int windows) {
        var enter=System.Threading.Tasks.Task.Run(()=>Console.ReadLine());
        for(bool busy=false;!enter.IsCompleted;Thread.Sleep(200)) {
            if(Cancelled)throw new OperationCanceledException();
            if(clients[0].Exited)return false;
            // The same person all week long, who sees every morning what there is to do.
            bool playing=weekly && busy?clients[0].Day!="Lobby":clients[0].Playing;
            if(playing && !busy) {
                // Stage 8A: one of each kind, in another order every time.
                var kinds=new[]{"novice","ordinary","expert"}.OrderBy(k=>Guid.NewGuid()).ToArray();int next=0;
                foreach(var bot in clients.Skip(windows))if(!bot.Exited){bot.Send("natural");bot.Send("natural "+kinds[next++%3]);bot.Send(weekly?"daily":"work");}
            }
            busy=playing;
        }
        return true;
    }
    static void Session(int windows,int total,bool model=false) {
        var server=Server(windows==0);var clients=new List<Peer>();
        for(int i=0;i<total;i++) {
            if(i<windows)Info("Window "+(i+1)+": click Connect (127.0.0.1:5000). First window is host.");
            var p=i<windows?Start("client-"+(i+1),"client","--report"):Start("bot-"+(i+1),"client","--headless 127.0.0.1:5000");
            clients.Add(p);
            // Wait for the new window first: manual input can take longer than a network update.
            p.State(i+1,false,i<windows,server.Map,server.Report);
            Check(clients,server,windows,false,total);
        }
        if(model) {
            clients[0].Send("model");
            foreach(var p in clients)p.Wait(()=>p.View.mode=="Model",15,"Model mode");
        }
        if(windows==0)clients[0].Send("start");
        else Info("Check the roster and press Start match in the FIRST window. Only the host has controls.");
        Check(clients,server,windows,true,total);
        if(windows==0 && clients.Count(p=>p.View.role==(observer?"Observer":"Doppelganger"))!=(model?0:1))throw new IOException("Role assignment error");
        if(windows>0) {
            Console.WriteLine("Check the day, private roles and walking (mouse, WASD, Shift; Esc frees the mouse). Press ENTER here to disconnect bots, or just close the game window.");
            if(!Play(clients,windows)){Info("The game window was closed.");return;}
        }
        while(clients.Count>Math.Max(windows,1)) {
            clients.Last().Close("leave");clients.RemoveAt(clients.Count-1);Check(clients,server,windows,true,total);
        }
        if(windows==2) {
            Info("Press Esc and click Leave in the SECOND window. Check in the first window that its body is gone.");
            clients.RemoveAt(1);Check(clients,server,1,true,total);
        }
        if(windows>0) {
            Console.WriteLine("Type YES only if all visual checks passed. Enter stops the session.");
            if(!String.Equals(Console.ReadLine(),"YES",StringComparison.OrdinalIgnoreCase))
                throw new IOException("Visual checks NOT confirmed");
            Info("User confirmed visual checks");
        }
        server.Close("exit");Info("Network checks passed");
    }
    // Stage 9: four bots and the AI play a week by themselves, at the usual speed.
    static void Week() {
        if(!weekly)throw new IOException("This build has no week yet");
        var server=Server();var clients=new List<Peer>();
        for(int i=0;i<4;i++) {
            clients.Add(Start("bot-"+(i+1),"client","--headless 127.0.0.1:5000"));
            clients[i].State(i+1,false,false,server.Map,server.Report);
        }
        clients[0].Send("model");
        foreach(var p in clients)p.Wait(()=>p.View.mode=="Model",15,"Model mode");
        foreach(var p in clients){p.Send("natural expert");p.Send("daily");}
        clients[0].Send("start");
        clients[0].Wait(()=>clients[0].Day.StartsWith("day "),30,"the first day");
        string last="";
        for(int quiet=0;quiet<60;Thread.Sleep(500)) {
            if(Cancelled)throw new OperationCanceledException();
            if(clients.Any(p=>p.Exited) || server.Exited)throw new IOException("A process of the match stopped. See logs.");
            string now=clients[0].Day;
            if(now!=last){Info(DateTime.Now.ToString("HH:mm:ss")+" "+(now=="Ended"?"results":now));last=now;}
            // The pause between two days is 20 seconds long; after the last one nothing comes.
            quiet=now=="Ended"?quiet+1:0;
        }
        foreach(var p in clients)if(p.Day!="Ended")throw new IOException("The clients disagree about the end");
        clients[0].Send("again");
        foreach(var p in clients)p.Wait(()=>p.Day=="Lobby",30,"the lobby");
        Info("The week is over, the lobby is open again");
        server.Close("exit");Info("Network checks passed");
    }
    static string Menu() {
        string[] modes={"test","quick","client","server","auto","eight","update","verify","rollback","model","week"};
        Console.WriteLine("Doppely - local testing\n1  Two windows + two bots (acceptance)\n2  One window + three bots\n3  Client only\n4  Loopback server only\n5  Automatic test: four clients\n6  Automatic test: eight clients\n7  Install local package\n8  Verify files\n9  Roll back\n10 Automatic test: four clients and the AI\n11 Automatic test: a week of bots and the AI (about 90 minutes)");
        int n;return Int32.TryParse(Console.ReadLine(),out n) && n>0 && n<=modes.Length?modes[n-1]:"cancel";
    }
    static int Main(string[] args) {
        Environment.CurrentDirectory=AppDomain.CurrentDomain.BaseDirectory;
        var tmp=Directory.CreateDirectory("cache/tmp").FullName;
        Environment.SetEnvironmentVariable("TEMP",tmp);
        Environment.SetEnvironmentVariable("TMP",tmp);
        Console.CancelKeyPress+=(o,e)=>{e.Cancel=true;Cancelled=true;};
        string mode=args.Length==0?Menu():args[0];
        if(mode=="cancel")return 0;
        try {
            using(var guard=new FileStream(".session",FileMode.OpenOrCreate,FileAccess.Read,(mode=="update"||mode=="rollback")?FileShare.None:FileShare.Read)) {
                if(mode=="update"||mode=="rollback") {
                    foreach(var name in new[]{"client","server"}) {
                        string path=Path.GetFullPath("game/"+name+".exe");
                        foreach(var child in Process.GetProcessesByName(name)) using(child) {
                            try {
                                if(String.Equals(child.MainModule.FileName,path,StringComparison.OrdinalIgnoreCase))
                                    throw new IOException("Close Doppely before updating.");
                            } catch(InvalidOperationException) {} catch(System.ComponentModel.Win32Exception) {}
                        }
                    }
                    Update.Install(mode=="rollback");return 0;
                }
                var build=Update.Verify("game");if(mode=="verify")return 0;
                observer=build.protocol<8;weekly=build.protocol>=10;
                Dir=Path.Combine("logs","run-"+DateTime.Now.ToString("yyyyMMdd-HHmmss-fff")+"-"+Process.GetCurrentProcess().Id);
                Directory.CreateDirectory(Dir); Info("Build "+build.id+"; protocol "+build.protocol+"; "+mode+"; "+Dir);
                try {
                    switch(mode) {
                    case "test": Session(2,4);break;
                    case "quick": Session(1,4);break;
                    case "auto": Session(0,4);break;
                    case "eight": Session(0,8);break;
                    case "model": Session(0,4,true);break;
                    case "week": Week();break;
                    case "client": Start("client-1","client","").Join();break;
                    case "server": var server=Server(); Info("Press ENTER to stop."); Console.ReadLine();server.Close("exit");break;
                    default:throw new ArgumentException("Unknown mode");
                    }
                } finally {
                    bool failed=false;
                    Owned.Reverse();
                    foreach(var peer in Owned)try {peer.Dispose();} catch(Exception e){failed=true;Info(e.Message);}
                    if(failed)throw new IOException("Cleanup failed. Check session.log.");
                }
            }
            return 0;
        } catch(Exception ex) {Info("ERROR: "+ex.Message);return 1;}
        finally {if(args.Length==0){Console.WriteLine("Press ENTER to close."); Console.ReadLine();}}
    }
}
