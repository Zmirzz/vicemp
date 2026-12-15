using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Cryptography;
using System.Windows.Forms;

[assembly: AssemblyTitle("ViceMP Launcher")]
[assembly: AssemblyProduct("ViceMP")]
[assembly: AssemblyCompany("ViceMP")]

internal static class Program
{
    static string Hash(Stream stream)
    {
        using (var sha = SHA256.Create())
            return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant();
    }

    static void CheckPath(string path)
    {
        for (var dir = new DirectoryInfo(path); dir != null; dir = dir.Parent)
            if (dir.Exists && (dir.Attributes & FileAttributes.ReparsePoint) != 0)
                throw new IOException("Linked directory refused: " + dir.FullName);
    }

    // Only the embedded archive is accepted. Verify cached files before using them again.
    static string Prepare(string portable)
    {
        using (var payload = Assembly.GetExecutingAssembly().GetManifestResourceStream("ViceMP.zip"))
        {
            string root = Path.Combine(portable, "app", Hash(payload).Substring(0, 20));
            CheckPath(root);
            Directory.CreateDirectory(root);
            payload.Position = 0;
            using (var zip = new ZipArchive(payload, ZipArchiveMode.Read))
            foreach (var entry in zip.Entries)
            {
                string file = Path.GetFullPath(Path.Combine(root, entry.FullName));
                if (!file.StartsWith(root + "\\", StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("Invalid package path");
                string folder = Path.GetDirectoryName(file);
                CheckPath(folder);
                Directory.CreateDirectory(folder);
                if (File.Exists(file))
                {
                    if ((File.GetAttributes(file) & FileAttributes.ReparsePoint) != 0)
                        throw new IOException("Linked file refused: " + file);
                    using (var expected = entry.Open())
                    using (var actual = File.OpenRead(file))
                        if (Hash(expected) == Hash(actual)) continue;
                }
                string temp = file + "." + Guid.NewGuid().ToString("N");
                try
                {
                    entry.ExtractToFile(temp);
                    if (File.Exists(file)) File.Replace(temp, file, null);
                    else File.Move(temp, file);
                }
                finally { if (File.Exists(temp)) File.Delete(temp); }
            }
            return root;
        }
    }

    [STAThread]
    static int Main(string[] args)
    {
        bool test = args.Length == 1 && args[0] == "--self-test";
        if (!test && args.Length != 0) return 2;
        try
        {
            string home = AppDomain.CurrentDomain.BaseDirectory;
            string protectedDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "app.skuza.vodka");
            if (home.StartsWith(protectedDir + "\\", StringComparison.OrdinalIgnoreCase) ||
                new DriveInfo(Path.GetPathRoot(home)).DriveType == DriveType.Network || home.StartsWith(@"\\"))
                throw new IOException("Place ViceMP.exe in its own writable local folder outside Vodka.");
            string portable = Path.Combine(home, "portable");
            CheckPath(portable);
            Directory.CreateDirectory(portable);
            var lockPath = Path.Combine(portable, "launcher.lock");
            using (File.Open(lockPath, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None))
            {
                string root = Prepare(portable);
                string script = Path.Combine(root, "scripts", test ? "test-launcher.ps1" : "launcher.ps1");
                var start = new ProcessStartInfo {
                    FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
                    Arguments = "-NoLogo -NoProfile -NonInteractive -STA -ExecutionPolicy Bypass -File \"" + script + "\"",
                    WorkingDirectory = root,
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    RedirectStandardError = true,
                    RedirectStandardOutput = true
                };
                using (var child = Process.Start(start))
                {
                    var errors = child.StandardError.ReadToEndAsync();
                    var output = child.StandardOutput.ReadToEndAsync();
                    child.WaitForExit();
                    if (test) File.WriteAllText(Path.Combine(portable, "self-test.log"), output.Result + errors.Result);
                    if (child.ExitCode != 0) throw new Exception(errors.Result + "\nLauncher exited with code " + child.ExitCode);
                }
            }
            return 0;
        }
        catch (Exception ex)
        {
            if (test) Console.Error.WriteLine(ex);
            if (!test) MessageBox.Show(ex.Message, "ViceMP could not start", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }
}
