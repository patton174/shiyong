[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$LibraryPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$LibraryPath = [IO.Path]::GetFullPath($LibraryPath)
if (-not (Test-Path -LiteralPath $LibraryPath -PathType Leaf)) {
    throw "AI module was not found: $LibraryPath"
}

if (-not ("ShiyongAiModuleProbe" -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class ShiyongAiModuleProbe
{
    private const uint LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR = 0x00000100;
    private const uint LOAD_LIBRARY_SEARCH_SYSTEM32 = 0x00000800;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GetProcAddress(IntPtr module, string name);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool FreeLibrary(IntPtr module);

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate uint UInt32Procedure();

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate ulong UInt64Procedure();

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate int Int32Procedure();

    public static string Run(string path)
    {
        IntPtr module = LoadLibraryExW(
            path,
            IntPtr.Zero,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        );
        if (module == IntPtr.Zero)
            throw new Win32Exception(Marshal.GetLastWin32Error(), "Cannot load AI module");
        try
        {
            uint abi = Load<UInt32Procedure>(module, "shiyong_ai_abi_version")();
            ulong capabilities = Load<UInt64Procedure>(module, "shiyong_ai_capabilities")();
            int selfTest = Load<Int32Procedure>(module, "shiyong_ai_self_test")();
            if (abi != 1) throw new InvalidOperationException("AI module ABI mismatch");
            if (capabilities == 0) throw new InvalidOperationException("AI module has no capabilities");
            if (selfTest != 0) throw new InvalidOperationException("AI module contract self-test failed");
            return "{\"abi_version\":" + abi
                + ",\"capabilities\":" + capabilities
                + ",\"contract_self_test\":\"passed\"}";
        }
        finally
        {
            FreeLibrary(module);
        }
    }

    private static T Load<T>(IntPtr module, string name) where T : class
    {
        IntPtr address = GetProcAddress(module, name);
        if (address == IntPtr.Zero)
            throw new EntryPointNotFoundException(name);
        return Marshal.GetDelegateForFunctionPointer(address, typeof(T)) as T;
    }
}
'@
}

[ShiyongAiModuleProbe]::Run($LibraryPath)
