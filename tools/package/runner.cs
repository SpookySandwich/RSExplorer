// For Test-SetupOnRunner.ps1. GitHub's machines run everything with an administrator's full rights, which hardly anyone
// has when they start a setup. Person starts a program with the rights that a person has.
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text;
using System.Threading;

public static class Person
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Startup { public int size; public string reserved, desktop, title; public int x, y, width, height, columns, rows, fill, flags; public short show, more; public IntPtr reserved2, input, output, error; }
    [StructLayout(LayoutKind.Sequential)] struct Started { public IntPtr process, thread; public int id, threadId; }
    [StructLayout(LayoutKind.Sequential)] struct Label { public IntPtr sid; public int attributes; }

    [DllImport("kernel32")] static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32")] static extern uint WaitForSingleObject(IntPtr handle, int milliseconds);
    [DllImport("kernel32")] static extern bool GetExitCodeProcess(IntPtr process, out int code);
    [DllImport("advapi32", SetLastError = true)] static extern bool OpenProcessToken(IntPtr process, int access, out IntPtr token);
    [DllImport("advapi32", SetLastError = true)] static extern bool CreateRestrictedToken(IntPtr token, int flags, int a, IntPtr b, int c, IntPtr d, int e, IntPtr f, out IntPtr limited);
    [DllImport("advapi32", SetLastError = true)] static extern bool SetTokenInformation(IntPtr token, int kind, ref Label value, int size);
    [DllImport("advapi32", SetLastError = true)] static extern bool SetTokenInformation(IntPtr token, int kind, ref IntPtr value, int size);
    [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool ConvertStringSidToSidW(string text, out IntPtr sid);
    [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string text, int revision, out IntPtr descriptor, IntPtr size);
    [DllImport("advapi32", SetLastError = true)] static extern bool GetSecurityDescriptorDacl(IntPtr descriptor, out bool present, out IntPtr list, out bool defaulted);
    [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateProcessAsUserW(IntPtr token, string program, StringBuilder command, IntPtr a, IntPtr b, bool inherit, int flags, IntPtr environment, string folder, ref Startup startup, out Started started);

    static void Check(bool done) { if (!done) throw new Win32Exception(); }

    static IntPtr token;

    /// The token that Windows makes for an administrator who has not approved anything: the group only denies, few
    /// privileges are left, and the integrity level is medium. What it creates belongs to the user.
    static IntPtr Token()
    {
        if (token != IntPtr.Zero) return token;
        IntPtr own, limited, sid, descriptor, list;
        bool present, defaulted;
        Check(OpenProcessToken(GetCurrentProcess(), 0xF01FF, out own));
        Check(CreateRestrictedToken(own, 4 /* LUA_TOKEN */, 0, IntPtr.Zero, 0, IntPtr.Zero, 0, IntPtr.Zero, out limited));
        var user = WindowsIdentity.GetCurrent().User.Value;
        Check(ConvertStringSidToSidW(user, out sid));
        Check(SetTokenInformation(limited, 4 /* TokenOwner */, ref sid, IntPtr.Size));
        Check(ConvertStringSecurityDescriptorToSecurityDescriptorW("D:(A;;GA;;;SY)(A;;GA;;;" + user + ")", 1, out descriptor, IntPtr.Zero));
        Check(GetSecurityDescriptorDacl(descriptor, out present, out list, out defaulted));
        Check(SetTokenInformation(limited, 6 /* TokenDefaultDacl */, ref list, IntPtr.Size));
        var label = new Label { attributes = 0x20 };
        Check(ConvertStringSidToSidW("S-1-16-8192", out label.sid));
        Check(SetTokenInformation(limited, 25 /* TokenIntegrityLevel */, ref label, Marshal.SizeOf<Label>()));
        CloseHandle(own);
        return token = limited;
    }

    static Started Create(string command)
    {
        var startup = new Startup { size = Marshal.SizeOf<Startup>(), desktop = @"winsta0\default" };
        Started started;
        Check(CreateProcessAsUserW(Token(), null, new StringBuilder(command), IntPtr.Zero, IntPtr.Zero, false, 0x08000000 /* no console window */, IntPtr.Zero, Environment.SystemDirectory, ref startup, out started));
        CloseHandle(started.thread);
        return started;
    }

    /// Starts a command line and returns the process's id.
    public static int Start(string command)
    {
        var started = Create(command);
        CloseHandle(started.process);
        return started.id;
    }

    /// Runs a command line and returns its exit code.
    public static int Run(string command, int seconds)
    {
        var started = Create(command);
        try
        {
            if (WaitForSingleObject(started.process, seconds * 1000) != 0) throw new TimeoutException("Still running after " + seconds + " s: " + command);
            int code;
            Check(GetExitCodeProcess(started.process, out code));
            return code;
        }
        finally { CloseHandle(started.process); }
    }
}

/// The windows on the screen, by handle.
public static class Screen
{
    public struct Window { public IntPtr Handle; public int Process; public string Class, Title; }
    delegate bool Each(IntPtr window, IntPtr value);
    [StructLayout(LayoutKind.Sequential)] struct Box { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)] struct Spot { public int x, y; }

    [DllImport("user32")] static extern bool EnumWindows(Each each, IntPtr value);
    [DllImport("user32")] static extern bool EnumChildWindows(IntPtr parent, Each each, IntPtr value);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32")] static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32")] static extern int GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int length);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int length);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr window, int message, IntPtr a, IntPtr b);
    [DllImport("user32")] static extern bool ScreenToClient(IntPtr window, ref Spot spot);
    [DllImport("user32")] static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, int flags);
    [DllImport("dwmapi")] static extern int DwmGetWindowAttribute(IntPtr window, int kind, out Box box, int size);

    static Window Describe(IntPtr handle)
    {
        var text = new StringBuilder(512);
        var window = new Window { Handle = handle };
        GetWindowThreadProcessId(handle, out window.Process);
        GetClassNameW(handle, text, 512); window.Class = text.ToString();
        text.Clear(); GetWindowTextW(handle, text, 512); window.Title = text.ToString();
        return window;
    }

    public static List<Window> Windows()
    {
        var found = new List<Window>();
        EnumWindows((window, _) => { if (IsWindowVisible(window)) found.Add(Describe(window)); return true; }, IntPtr.Zero);
        return found;
    }

    /// What can be pressed or read in a window: the visible, enabled windows inside it.
    public static List<Window> Inside(IntPtr parent)
    {
        var found = new List<Window>();
        EnumChildWindows(parent, (window, _) => { if (IsWindowVisible(window) && IsWindowEnabled(window)) found.Add(Describe(window)); return true; }, IntPtr.Zero);
        return found;
    }

    public static void Close(IntPtr window) { PostMessageW(window, 0x10, IntPtr.Zero, IntPtr.Zero); }
    public static void Press(IntPtr button) { PostMessageW(button, 0xF5 /* BM_CLICK */, IntPtr.Zero, IntPtr.Zero); }
    /// Presses a button of one of Windows' own task dialogs, such as 6 for Yes.
    public static void Answer(IntPtr dialog, int button) { PostMessageW(dialog, 0x466 /* TDM_CLICK_BUTTON */, (IntPtr)button, IntPtr.Zero); }

    /// Clicks into a window that draws its own controls.
    public static void Click(IntPtr window, int x, int y)
    {
        var spot = new Spot { x = x, y = y };
        ScreenToClient(window, ref spot);
        var place = (IntPtr)((spot.y << 16) | (spot.x & 0xFFFF));
        PostMessageW(window, 0x200, IntPtr.Zero, place); Thread.Sleep(120);
        PostMessageW(window, 0x201, (IntPtr)1, place); Thread.Sleep(60);
        PostMessageW(window, 0x202, IntPtr.Zero, place);
    }

    public static void Picture(IntPtr window, string file)
    {
        SetWindowPos(window, (IntPtr)(-1), 0, 0, 0, 0, 0x13 /* topmost, in its place, not activated */);
        Thread.Sleep(400);
        Box box;
        DwmGetWindowAttribute(window, 9 /* the frame without its shadow */, out box, Marshal.SizeOf<Box>());
        using (var picture = new Bitmap(box.right - box.left, box.bottom - box.top))
        {
            using (var canvas = Graphics.FromImage(picture)) canvas.CopyFromScreen(box.left, box.top, 0, 0, picture.Size);
            picture.Save(file);
        }
        SetWindowPos(window, (IntPtr)(-2), 0, 0, 0, 0, 0x13);
    }
}
