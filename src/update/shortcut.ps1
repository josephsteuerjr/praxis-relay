# WScript.Shell uses the system ANSI code page. Use IShellLinkW even if the
# account, the program or the shortcut is outside that code page.
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
[ComImport, Guid("00021401-0000-0000-C000-000000000046")]
class ShellLinkObject {}
[ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IShellLinkW {
 void GetPath([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder s,int n,IntPtr data,uint flags);
 void GetIDList(out IntPtr p);
 void SetIDList(IntPtr p);
 void GetDescription([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder s,int n);
 void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string s);
 void GetWorkingDirectory([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder s,int n);
 void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string s);
 void GetArguments([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder s,int n);
 void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string s);
 void GetHotkey(out short key);
 void SetHotkey(short key);
 void GetShowCmd(out int cmd);
 void SetShowCmd(int cmd);
 void GetIconLocation(IntPtr s,int n,out int i);
 void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string s,int i);
 void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string s,uint reserved);
 void Resolve(IntPtr hwnd,uint flags);
 void SetPath([MarshalAs(UnmanagedType.LPWStr)] string s);
}
public class RelayLink {
 readonly IShellLinkW link = (IShellLinkW)new ShellLinkObject();
 readonly string path;
 public RelayLink(string name,bool load) {
  path=name;
  if(load) ((IPersistFile)link).Load(name,0);
 }
 public string TargetPath {
  get {var b=new StringBuilder(32768);link.GetPath(b,b.Capacity,IntPtr.Zero,4);return b.ToString();}
  set {link.SetPath(value);}
 }
 public string Description {
  get {var b=new StringBuilder(1024);link.GetDescription(b,b.Capacity);return b.ToString();}
  set {link.SetDescription(value);}
 }
 public string WorkingDirectory {
  get {var b=new StringBuilder(32768);link.GetWorkingDirectory(b,b.Capacity);return b.ToString();}
  set {link.SetWorkingDirectory(value);}
 }
 public string Arguments { get {var b=new StringBuilder(32768);link.GetArguments(b,b.Capacity);return b.ToString();} }
 public void Save() {((IPersistFile)link).Save(path,true);}
}
'@
