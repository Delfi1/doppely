using System;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Collections.Generic;
using System.Security.Cryptography;
using System.Web.Script.Serialization;

static class Update {
    const string Game = "game", Stage = "cache/installing";
    const string Package = "cache/release/Doppely.zip", Pointer = "backups/rollback.txt";
    static void Plain(string path) {
        Require((File.GetAttributes(path) & FileAttributes.ReparsePoint)==0, "Unexpected link: "+path);
    }
    static readonly string[] Names = { "client.exe", "server.exe", "assets/Lif.png", "assets/server/rooms.json", "ui/dist/app.js", "ui/dist/vendor.js", "build.json" };
    public sealed class Part { public string path {get;set;} public long size {get;set;} public string sha256 {get;set;} }
    public sealed class Manifest { public string id {get;set;} public int protocol {get;set;} public string platform {get;set;} public Part[] files {get;set;} }
    static string Hash(string path) {
        if (!File.Exists(path)) return "-";
        using (var h = SHA256.Create()) using (var input = File.OpenRead(path))
            return BitConverter.ToString(h.ComputeHash(input)).Replace("-", "").ToLowerInvariant();
    }
    static void Require(bool condition, string message) { if (!condition) throw new IOException(message); }
    static void Inspect(string folder, string prefix = "") {
        if (!Directory.Exists(folder)) return;
        Require((File.GetAttributes(folder) & FileAttributes.ReparsePoint)==0, "Unexpected link: " + folder);
        foreach (string path in Directory.GetFileSystemEntries(folder)) {
            string name = prefix + Path.GetFileName(path);
            var attrs = File.GetAttributes(path);
            Require((attrs & FileAttributes.ReparsePoint)==0,"Unexpected link: "+path);
            if ((attrs & FileAttributes.Directory)!=0) {
                Require(Names.Any(n=>n.StartsWith(name + "/",StringComparison.Ordinal)), "Unknown folder: "+path);
                Inspect(path, name+"/");
            } else Require(Names.Contains(name),"Unknown file: "+path+"; move it before updating.");
        }
    }
    static void Clean(string folder) {
        if (Directory.Exists(folder)) { Inspect(folder); Directory.Delete(folder,true); }
    }
    static void CopyEntry(ZipArchiveEntry entry, string target, long size) {
        Require(entry.Length==size && size>=0 && size<=1073741824,"Unexpected size: "+target);
        Directory.CreateDirectory(Path.GetDirectoryName(target));
        using (var input=entry.Open()) using(var output=File.Open(target,FileMode.CreateNew,FileAccess.Write)) {
            byte[] buf=new byte[65536]; int count;
            while((count=input.Read(buf,0,buf.Length))>0) {
                Require(output.Length+count<=size,"Excess data"); output.Write(buf,0,count);
            }
            Require(output.Length==size,"Truncated file");
        }
    }
    public static Manifest Read(string folder) {
        Inspect(folder);
        Require(new FileInfo(Path.Combine(folder,"build.json")).Length<65536,"Invalid manifest");
        var info=new JavaScriptSerializer().Deserialize<Manifest>(File.ReadAllText(Path.Combine(folder,"build.json")));
        Require(info.platform=="win-x64" && info.files.Length==Names.Length-1,"Unexpected platform or file list");
        // Protocol 6 since stage 6. Later ones are taken too, so that a new stage needs no new
        // Doppely.exe; kits down to protocol 2 stay installable for Rollback.bat.
        Require(info.protocol>=2 && info.protocol<=999 && info.id!=null && System.Text.RegularExpressions.Regex.IsMatch(info.id,@"\A[0-9a-f]{16}\z"),"Unsupported protocol or build ID");
        for(int i=0;i<info.files.Length;i++) {
            var p=info.files[i];
            Require(p.path==Names[i] && p.size>0 && p.size<=1073741824 && p.sha256!=null &&
                System.Text.RegularExpressions.Regex.IsMatch(p.sha256,@"\A[0-9a-f]{64}\z"),"Bad file metadata");
        }
        return info;
    }
    public static Manifest Verify(string folder) {
        var info=Read(folder);
        for(int i=0;i<info.files.Length;i++) {
            var part=info.files[i]; string path=Path.Combine(folder,Names[i]);
            Require(part.path==Names[i] && new FileInfo(path).Length==part.size && Hash(path)==part.sha256,"SHA256 mismatch: "+path);
        }
        Console.WriteLine("Verified: {0} files; build {1}, protocol {2}",info.files.Length,info.id,info.protocol);
        return info;
    }
    static string PreviousPath(string pointer=Pointer) {
        Require(File.Exists(pointer),"No previous build available.");
        Plain(pointer);
        string id=File.ReadAllText(pointer).Trim();
        Require(System.Text.RegularExpressions.Regex.IsMatch(id,@"\A[0-9a-f]{16}\z"),"Invalid rollback ID");
        string path="backups/game-"+id;
        Require(Verify(path).id==id,"Wrong backup ID");
        return path;
    }
    static void Activate(string next,Manifest current) {
        string old=current==null ? "backups/damaged-"+Guid.NewGuid().ToString("N") : "backups/game-"+current.id;
        Require(!Directory.Exists(old),"Conflicting backup: "+old);
        string temp=Pointer+".new";
        if(current!=null) {
            Require(!File.Exists(temp),"Inspect incomplete rollback metadata: "+temp);
            if(File.Exists(Pointer)) Plain(Pointer);
            File.WriteAllText(temp,current.id);
        }
        Directory.Move(Game,old);
        try {
            Directory.Move(next,Game);
            Verify(Game);
            if(current!=null) {
                if(File.Exists(Pointer)) File.Replace(temp,Pointer,null);
                else File.Move(temp,Pointer);
            }
        } catch {
            if(Directory.Exists(Game)) Directory.Move(Game,next);
            Directory.Move(old,Game);
            if(current!=null && File.Exists(temp)) File.Delete(temp);
            throw;
        }
        Console.WriteLine("Active game verified. Previous files: "+old);
    }
    public static void Install(bool rollback) {
        Directory.CreateDirectory("backups"); Plain("backups");
        if(!Directory.Exists(Game)) {
            string pointer=File.Exists(Pointer+".new") ? Pointer+".new" : Pointer;
            Directory.Move(PreviousPath(pointer),Game);
            if(pointer!=Pointer) File.Delete(pointer);
            Console.WriteLine("Recovered previous game. Retry the requested action.");
            return;
        }
        Inspect(Game);
        if(File.Exists(Pointer+".new")) {
            string pending=Pointer+".new";
            Plain(pending);
            if(File.ReadAllText(pending).Trim()==Verify(Game).id) File.Delete(pending);
            else {
                PreviousPath(pending);
                if(File.Exists(Pointer)) File.Replace(pending,Pointer,null);
                else File.Move(pending,Pointer);
            }
        }
        Manifest current;
        try { current=Verify(Game); }
        catch(IOException) {
            current=null;
            Console.WriteLine("Existing kit damaged. Preserving it separately.");
        }
        if(rollback) {Activate(PreviousPath(),current);return;}
        Require(File.Exists(Package) && File.Exists(Package+".sha256"),"No local package. Build first. Game unchanged.");
        Plain("cache"); Plain("cache/release"); Plain(Package); Plain(Package+".sha256");
        Require(Hash(Package)==File.ReadAllText(Package+".sha256").Trim(),"Invalid ZIP checksum");
        Require(!Directory.Exists(Stage),"Inspect unfinished staging folder: "+Stage);
        Directory.CreateDirectory(Stage);
        try {
            using(var zip=ZipFile.OpenRead(Package)) {
                var seen=new HashSet<string>();
                foreach(var item in zip.Entries)
                    Require(Names.Contains(item.FullName) && seen.Add(item.FullName),"Unknown or duplicate ZIP entry");
                Require(seen.SetEquals(Names),"Incomplete package");
                var meta=zip.GetEntry("build.json");
                Require(meta.Length<65536,"Invalid manifest");
                CopyEntry(meta,Path.Combine(Stage,"build.json"),meta.Length);
                var info=Read(Stage);
                if(current!=null && info.id==current.id) {
                    Require(Hash(Stage+"/build.json")==Hash(Game+"/build.json"),"Conflicting build ID");
                    Console.WriteLine("Already up to date.");return;
                }
                string saved="backups/game-"+info.id;
                if(Directory.Exists(saved)) {
                    Require(Verify(saved).id==info.id && Hash(saved+"/build.json")==Hash(Stage+"/build.json"),"Conflicting backup");
                    Activate(saved,current);return;
                }
                for(int i=0;i<info.files.Length;i++) {
                    string name=Names[i], target=Path.Combine(Stage,name);
                    Directory.CreateDirectory(Path.GetDirectoryName(target));
                    if(current!=null && current.files[i].sha256==info.files[i].sha256)
                        File.Copy(Path.Combine(Game,name),target);
                    else {
                        CopyEntry(zip.GetEntry(name),target,info.files[i].size);
                        Console.WriteLine("Updated: "+name);
                    }
                }
            }
            Verify(Stage);
            Activate(Stage,current);
        } finally {Clean(Stage);}
    }
}
