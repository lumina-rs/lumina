# Draws a text calibration sheet with DirectWrite and Direct2D: the text
# native Windows applications show.
#
#     powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File text_reference_dwrite.ps1 <manifest.json> <pixels> <cleartype|grayscale>
#     powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File text_reference_dwrite.ps1 desktop-face
#     powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File text_reference_dwrite.ps1 params
#
# Run by `tests/text_calibration.rs`, which documents the manifest and the
# pixels written back. Direct2D draws into an opaque 32bpp sRGB WIC bitmap
# (B8G8R8A8_UNORM, D2D1_ALPHA_MODE_IGNORE) at 96 * scale DPI using the primary
# monitor's DirectWrite rendering parameters, with antialiasing set to either
# ClearType (the default for opaque Windows surfaces) or grayscale (as used on
# transparent layers or when ClearType is disabled).
#
# `desktop-face` answers with the face Windows names as its interface message
# font: its family name on line 1 and its font file path on line 2.

$ErrorActionPreference = 'Stop'

$code = @'
using System;
using System.Collections;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Web.Script.Serialization;

public static class DWriteReference
{
    private const int S_OK = 0;
    private const uint CLSCTX_INPROC_SERVER = 1;
    private const uint D2D1_FACTORY_TYPE_SINGLE_THREADED = 0;
    private const uint DWRITE_FACTORY_TYPE_SHARED = 0;
    private const uint DWRITE_FONT_STYLE_NORMAL = 0;
    private const uint DWRITE_FONT_STRETCH_NORMAL = 5;
    private const uint D2D1_RENDER_TARGET_TYPE_SOFTWARE = 1;
    private const uint DXGI_FORMAT_B8G8R8A8_UNORM = 87;
    private const uint D2D1_ALPHA_MODE_IGNORE = 3;
    private const uint D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE = 1;
    private const uint D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE = 2;
    private const uint D2D1_DRAW_TEXT_OPTIONS_NONE = 0;
    private const uint WICBitmapCacheOnLoad = 2;
    private const uint MONITOR_DEFAULTTOPRIMARY = 1;

    private static Guid CLSID_WICImagingFactory = new Guid("cacaf262-9370-4615-a13b-9f5539da4c0a");
    private static Guid IID_IWICImagingFactory = new Guid("ec5ec8a9-c395-4314-9c77-54d7a935ff70");
    private static Guid GUID_WICPixelFormat32bppBGR = new Guid("6fddc324-4e03-4bfe-b185-3d77768dc90e");
    private static Guid IID_ID2D1Factory = new Guid("06152247-6f50-465a-9245-118bfd3b6007");
    private static Guid IID_IDWriteFactory5 = new Guid("958DB99A-BE2A-4F09-AF7D-65189803D1D3");
    private static Guid IID_IDWriteTextFormat3 = new Guid("6D3B5641-E550-430D-A85B-B7BF48A93427");
    private static Guid IID_IDWriteLocalFontFileLoader = new Guid("b2d9f3ec-c9fe-4a11-a2ec-d86208f7c0a2");
    private static Guid IID_IDWriteRenderingParams1 = new Guid("94413cf4-a6fc-4248-8b50-6674348fcad3");

    [StructLayout(LayoutKind.Sequential)]
    private struct D2D1_PIXEL_FORMAT
    {
        public uint format;
        public uint alphaMode;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct D2D1_RENDER_TARGET_PROPERTIES
    {
        public uint type;
        public D2D1_PIXEL_FORMAT pixelFormat;
        public float dpiX;
        public float dpiY;
        public uint usage;
        public uint minLevel;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct D2D1_COLOR_F
    {
        public float r, g, b, a;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct D2D1_POINT_2F
    {
        public float x, y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DWRITE_LINE_METRICS
    {
        public uint length;
        public uint trailingWhitespaceLength;
        public uint newlineLength;
        public float height;
        public float baseline;
        public int isTrimmed;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DWRITE_FONT_AXIS_VALUE
    {
        public uint axisTag;
        public float value;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT
    {
        public int X, Y;
    }

    [DllImport("ole32.dll")]
    private static extern int CoCreateInstance(
        ref Guid rclsid, IntPtr pUnkOuter, uint dwClsContext, ref Guid riid, out IntPtr ppv);

    [DllImport("d2d1.dll")]
    private static extern int D2D1CreateFactory(
        uint factoryType, ref Guid riid, IntPtr pFactoryOptions, out IntPtr ppIFactory);

    [DllImport("dwrite.dll")]
    private static extern int DWriteCreateFactory(
        uint factoryType, ref Guid iid, out IntPtr factory);

    [DllImport("user32.dll")]
    private static extern IntPtr MonitorFromPoint(POINT pt, uint dwFlags);

    // COM vtable delegates (slots verified against Windows SDK 10.0.26100.0 headers).
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int WIC_CreateBitmap(
        IntPtr self, uint width, uint height, ref Guid pixelFormat, uint option, out IntPtr bitmap);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int WIC_CopyPixels(
        IntPtr self, IntPtr rect, uint stride, uint bufferSize, [Out] byte[] buffer);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int D2D_CreateWicBitmapRenderTarget(
        IntPtr self, IntPtr target, ref D2D1_RENDER_TARGET_PROPERTIES props, out IntPtr rt);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int D2D_CreateSolidColorBrush(
        IntPtr self, ref D2D1_COLOR_F color, IntPtr brushProps, out IntPtr brush);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void D2D_DrawTextLayout(
        IntPtr self, D2D1_POINT_2F origin, IntPtr textLayout, IntPtr brush, uint options);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void D2D_SetTextAntialiasMode(IntPtr self, uint mode);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void D2D_SetTextRenderingParams(IntPtr self, IntPtr renderingParams);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void D2D_Clear(IntPtr self, ref D2D1_COLOR_F clearColor);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate void D2D_BeginDraw(IntPtr self);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int D2D_EndDraw(IntPtr self, out ulong tag1, out ulong tag2);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_GetSystemFontCollection(
        IntPtr self, out IntPtr fontCollection, [MarshalAs(UnmanagedType.Bool)] bool checkForUpdates);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_CreateFontFileReference(
        IntPtr self, [MarshalAs(UnmanagedType.LPWStr)] string filePath, IntPtr lastWriteTime, out IntPtr fontFile);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_CreateRenderingParams(IntPtr self, out IntPtr renderingParams);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_CreateMonitorRenderingParams(IntPtr self, IntPtr monitor, out IntPtr renderingParams);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_CreateTextFormat(
        IntPtr self,
        [MarshalAs(UnmanagedType.LPWStr)] string familyName,
        IntPtr fontCollection,
        uint fontWeight,
        uint fontStyle,
        uint fontStretch,
        float fontSize,
        [MarshalAs(UnmanagedType.LPWStr)] string localeName,
        out IntPtr textFormat);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_CreateTextLayout(
        IntPtr self,
        [MarshalAs(UnmanagedType.LPWStr)] string text,
        uint stringLength,
        IntPtr textFormat,
        float maxWidth,
        float maxHeight,
        out IntPtr textLayout);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_CreateFontSetBuilder1(IntPtr self, out IntPtr fontSetBuilder);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_CreateFontCollectionFromFontSet(
        IntPtr self, IntPtr fontSet, out IntPtr fontCollection);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontSetBuilder_AddFontFile(IntPtr self, IntPtr fontFile);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontSetBuilder_CreateFontSet(IntPtr self, out IntPtr fontSet);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontCollection_FindFamilyName(
        IntPtr self, [MarshalAs(UnmanagedType.LPWStr)] string familyName, out uint index, out int exists);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontCollection_GetFontFamily(IntPtr self, uint index, out IntPtr fontFamily);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontFamily_GetFirstMatchingFont(
        IntPtr self, uint weight, uint stretch, uint style, out IntPtr font);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_Font_CreateFontFace(IntPtr self, out IntPtr fontFace);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontFace_GetFiles(IntPtr self, ref uint count, IntPtr[] fontFiles);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontFile_GetReferenceKey(
        IntPtr self, out IntPtr referenceKey, out uint referenceKeySize);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_FontFile_GetLoader(IntPtr self, out IntPtr loader);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_LocalLoader_GetFilePathLengthFromKey(
        IntPtr self, IntPtr key, uint keySize, out uint length);

    [UnmanagedFunctionPointer(CallingConvention.StdCall, CharSet = CharSet.Unicode)]
    private delegate int DW_LocalLoader_GetFilePathFromKey(
        IntPtr self, IntPtr key, uint keySize, [Out] StringBuilder path, uint size);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_TextFormat3_SetFontAxisValues(
        IntPtr self, [In] DWRITE_FONT_AXIS_VALUE[] values, uint count);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int DW_TextLayout_GetLineMetrics(
        IntPtr self, [Out] DWRITE_LINE_METRICS[] metrics, uint maxLineCount, out uint actualLineCount);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate float DW_RP_GetFloat(IntPtr self);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate uint DW_RP_GetUint(IntPtr self);

    private static T VTable<T>(IntPtr comPtr, int slot) where T : class
    {
        IntPtr vtbl = Marshal.ReadIntPtr(comPtr);
        IntPtr fn = Marshal.ReadIntPtr(vtbl, slot * IntPtr.Size);
        return Marshal.GetDelegateForFunctionPointer(fn, typeof(T)) as T;
    }

    private static void Check(int hr, string what)
    {
        if (hr < 0)
        {
            throw new Exception(string.Format("{0} failed with HRESULT 0x{1:X8}", what, hr));
        }
    }

    private static void Release(ref IntPtr ptr)
    {
        if (ptr != IntPtr.Zero)
        {
            Marshal.Release(ptr);
            ptr = IntPtr.Zero;
        }
    }

    private static uint OpenTypeTag(string tag)
    {
        if (tag.Length != 4) throw new Exception("variation axis tag must be 4 characters: " + tag);
        return ((uint)(byte)tag[3] << 24)
             | ((uint)(byte)tag[2] << 16)
             | ((uint)(byte)tag[1] << 8)
             | (uint)(byte)tag[0];
    }

    private static IntPtr CreateDWriteFactory()
    {
        IntPtr factory;
        Check(DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, ref IID_IDWriteFactory5, out factory), "DWriteCreateFactory");
        return factory;
    }

    public static void PrintParams()
    {
        IntPtr dw = CreateDWriteFactory();
        IntPtr defRp = IntPtr.Zero;
        IntPtr monRp = IntPtr.Zero;
        try
        {
            Check(VTable<DW_CreateRenderingParams>(dw, 10)(dw, out defRp), "CreateRenderingParams");
            IntPtr hMon = MonitorFromPoint(new POINT { X = 0, Y = 0 }, MONITOR_DEFAULTTOPRIMARY);
            Check(VTable<DW_CreateMonitorRenderingParams>(dw, 11)(dw, hMon, out monRp), "CreateMonitorRenderingParams");

            Action<string, IntPtr> show = (label, rp) =>
            {
                float gamma = VTable<DW_RP_GetFloat>(rp, 3)(rp);
                float contrast = VTable<DW_RP_GetFloat>(rp, 4)(rp);
                float ct = VTable<DW_RP_GetFloat>(rp, 5)(rp);
                uint geom = VTable<DW_RP_GetUint>(rp, 6)(rp);
                uint mode = VTable<DW_RP_GetUint>(rp, 7)(rp);
                float gsContrast = -1f;
                IntPtr rp1 = IntPtr.Zero;
                if (Marshal.QueryInterface(rp, ref IID_IDWriteRenderingParams1, out rp1) == S_OK)
                {
                    gsContrast = VTable<DW_RP_GetFloat>(rp1, 8)(rp1);
                    Release(ref rp1);
                }
                Console.WriteLine("{0}: gamma={1} enhancedContrast={2} grayscaleEnhancedContrast={3} clearTypeLevel={4} pixelGeometry={5} renderingMode={6}",
                    label, gamma, contrast, gsContrast, ct, geom, mode);
            };
            show("default", defRp);
            show("monitor", monRp);
        }
        finally
        {
            Release(ref monRp);
            Release(ref defRp);
            Release(ref dw);
        }
    }

    public static void DesktopFace()
    {
        string family = SystemFonts.MessageBoxFont.Name;
        IntPtr dw = CreateDWriteFactory();
        IntPtr sysCol = IntPtr.Zero;
        IntPtr fam = IntPtr.Zero;
        IntPtr font = IntPtr.Zero;
        IntPtr face = IntPtr.Zero;
        IntPtr fontFile = IntPtr.Zero;
        IntPtr loader = IntPtr.Zero;
        IntPtr localLoader = IntPtr.Zero;
        try
        {
            Check(VTable<DW_GetSystemFontCollection>(dw, 3)(dw, out sysCol, false), "GetSystemFontCollection");
            uint idx;
            int exists;
            Check(VTable<DW_FontCollection_FindFamilyName>(sysCol, 5)(sysCol, family, out idx, out exists), "FindFamilyName");
            if (exists == 0) throw new Exception("system font family not found in DirectWrite: " + family);

            Check(VTable<DW_FontCollection_GetFontFamily>(sysCol, 4)(sysCol, idx, out fam), "GetFontFamily");
            Check(VTable<DW_FontFamily_GetFirstMatchingFont>(fam, 7)(fam, 400, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, out font), "GetFirstMatchingFont");
            Check(VTable<DW_Font_CreateFontFace>(font, 13)(font, out face), "CreateFontFace");

            uint fileCount = 0;
            Check(VTable<DW_FontFace_GetFiles>(face, 4)(face, ref fileCount, null), "GetFiles(count)");
            if (fileCount == 0) throw new Exception("no font files for " + family);
            IntPtr[] files = new IntPtr[fileCount];
            Check(VTable<DW_FontFace_GetFiles>(face, 4)(face, ref fileCount, files), "GetFiles");
            fontFile = files[0];
            for (int i = 1; i < files.Length; i++) { IntPtr extra = files[i]; Release(ref extra); }

            IntPtr key;
            uint keySize;
            Check(VTable<DW_FontFile_GetReferenceKey>(fontFile, 3)(fontFile, out key, out keySize), "GetReferenceKey");
            Check(VTable<DW_FontFile_GetLoader>(fontFile, 4)(fontFile, out loader), "GetLoader");
            Check(Marshal.QueryInterface(loader, ref IID_IDWriteLocalFontFileLoader, out localLoader), "QI IDWriteLocalFontFileLoader");

            uint len;
            Check(VTable<DW_LocalLoader_GetFilePathLengthFromKey>(localLoader, 4)(localLoader, key, keySize, out len), "GetFilePathLengthFromKey");
            StringBuilder sb = new StringBuilder((int)len + 1);
            Check(VTable<DW_LocalLoader_GetFilePathFromKey>(localLoader, 5)(localLoader, key, keySize, sb, len + 1), "GetFilePathFromKey");

            Console.WriteLine(family);
            Console.WriteLine(sb.ToString());
        }
        finally
        {
            Release(ref localLoader);
            Release(ref loader);
            Release(ref fontFile);
            Release(ref face);
            Release(ref font);
            Release(ref fam);
            Release(ref sysCol);
            Release(ref dw);
        }
    }

    public static void Draw(string manifestPath, string pixelsPath, string modeName)
    {
        uint aaMode;
        if (modeName == "cleartype") aaMode = D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE;
        else if (modeName == "grayscale") aaMode = D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE;
        else throw new Exception("unknown mode: " + modeName);

        var ser = new JavaScriptSerializer { MaxJsonLength = int.MaxValue };
        var sheet = (Dictionary<string, object>)ser.DeserializeObject(File.ReadAllText(manifestPath, Encoding.UTF8));
        int scale = Convert.ToInt32(sheet["scale"]);
        var fonts = (object[])sheet["fonts"];
        var cells = (object[])sheet["cells"];

        IntPtr wic = IntPtr.Zero;
        IntPtr d2d = IntPtr.Zero;
        IntPtr dw = IntPtr.Zero;
        IntPtr rp = IntPtr.Zero;
        IntPtr builder = IntPtr.Zero;
        IntPtr fontSet = IntPtr.Zero;
        IntPtr fontCol = IntPtr.Zero;

        try
        {
            Check(CoCreateInstance(ref CLSID_WICImagingFactory, IntPtr.Zero, CLSCTX_INPROC_SERVER, ref IID_IWICImagingFactory, out wic), "CoCreateInstance WIC");
            Check(D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, ref IID_ID2D1Factory, IntPtr.Zero, out d2d), "D2D1CreateFactory");
            dw = CreateDWriteFactory();

            IntPtr hMon = MonitorFromPoint(new POINT { X = 0, Y = 0 }, MONITOR_DEFAULTTOPRIMARY);
            Check(VTable<DW_CreateMonitorRenderingParams>(dw, 11)(dw, hMon, out rp), "CreateMonitorRenderingParams");

            Check(VTable<DW_CreateFontSetBuilder1>(dw, 43)(dw, out builder), "CreateFontSetBuilder1");
            var variationsByKey = new Dictionary<string, Dictionary<string, float>>();
            foreach (Dictionary<string, object> f in fonts)
            {
                string file = (string)f["file"];
                IntPtr ff = IntPtr.Zero;
                try
                {
                    Check(VTable<DW_CreateFontFileReference>(dw, 7)(dw, file, IntPtr.Zero, out ff), "CreateFontFileReference " + file);
                    Check(VTable<DW_FontSetBuilder_AddFontFile>(builder, 7)(builder, ff), "AddFontFile " + file);
                }
                finally
                {
                    Release(ref ff);
                }
                var vars = new Dictionary<string, float>();
                var rawVars = (Dictionary<string, object>)f["variations"];
                foreach (var kv in rawVars)
                {
                    vars[kv.Key] = Convert.ToSingle(kv.Value);
                }
                string key = (string)f["family"] + " " + Convert.ToInt32(f["weight"]);
                variationsByKey[key] = vars;
            }

            Check(VTable<DW_FontSetBuilder_CreateFontSet>(builder, 6)(builder, out fontSet), "CreateFontSet");
            Check(VTable<DW_CreateFontCollectionFromFontSet>(dw, 37)(dw, fontSet, out fontCol), "CreateFontCollectionFromFontSet");

            // Confirm every requested family is in the loaded collection so DirectWrite cannot silently fall back.
            var checkedFamilies = new HashSet<string>();
            foreach (Dictionary<string, object> f in fonts)
            {
                string famName = (string)f["family"];
                if (checkedFamilies.Add(famName))
                {
                    uint idx;
                    int exists;
                    Check(VTable<DW_FontCollection_FindFamilyName>(fontCol, 5)(fontCol, famName, out idx, out exists), "FindFamilyName " + famName);
                    if (exists == 0) throw new Exception("loaded font files do not contain family: " + famName);
                }
            }

            var wicCreateBitmap = VTable<WIC_CreateBitmap>(wic, 17);
            var d2dCreateRt = VTable<D2D_CreateWicBitmapRenderTarget>(d2d, 13);
            var dwCreateTextFormat = VTable<DW_CreateTextFormat>(dw, 15);
            var dwCreateTextLayout = VTable<DW_CreateTextLayout>(dw, 18);

            var formatCache = new Dictionary<string, IntPtr>();
            try
            {
                using (var output = new FileStream(pixelsPath, FileMode.Create, FileAccess.Write, FileShare.None))
                {
                    foreach (Dictionary<string, object> cell in cells)
                    {
                        string text = (string)cell["text"];
                        string family = (string)cell["family"];
                        int weight = Convert.ToInt32(cell["weight"]);
                        float size = Convert.ToSingle(cell["size"]);
                        var inkArr = (object[])cell["ink"];
                        var paperArr = (object[])cell["paper"];
                        uint width = (uint)(Convert.ToInt32(cell["width"]) * scale);
                        uint height = (uint)(Convert.ToInt32(cell["height"]) * scale);
                        float x = Convert.ToSingle(cell["x"]);
                        float y = Convert.ToSingle(cell["y"]);

                        string fmtKey = family + "|" + weight + "|" + size.ToString("R");
                        IntPtr textFormat;
                        if (!formatCache.TryGetValue(fmtKey, out textFormat))
                        {
                            Check(dwCreateTextFormat(dw, family, fontCol, (uint)weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, "en-US", out textFormat), "CreateTextFormat");
                            Dictionary<string, float> vars;
                            if (variationsByKey.TryGetValue(family + " " + weight, out vars) && vars.Count > 0)
                            {
                                IntPtr tf3 = IntPtr.Zero;
                                try
                                {
                                    Check(Marshal.QueryInterface(textFormat, ref IID_IDWriteTextFormat3, out tf3), "QI IDWriteTextFormat3");
                                    var axes = new List<DWRITE_FONT_AXIS_VALUE>();
                                    axes.Add(new DWRITE_FONT_AXIS_VALUE { axisTag = OpenTypeTag("wght"), value = weight });
                                    foreach (var kv in vars)
                                    {
                                        axes.Add(new DWRITE_FONT_AXIS_VALUE { axisTag = OpenTypeTag(kv.Key), value = kv.Value });
                                    }
                                    Check(VTable<DW_TextFormat3_SetFontAxisValues>(tf3, 38)(tf3, axes.ToArray(), (uint)axes.Count), "SetFontAxisValues");
                                }
                                finally
                                {
                                    Release(ref tf3);
                                }
                            }
                            formatCache[fmtKey] = textFormat;
                        }

                        IntPtr layout = IntPtr.Zero;
                        IntPtr bitmap = IntPtr.Zero;
                        IntPtr rt = IntPtr.Zero;
                        IntPtr brush = IntPtr.Zero;
                        try
                        {
                            Check(dwCreateTextLayout(dw, text, (uint)text.Length, textFormat, 100000.0f, 100000.0f, out layout), "CreateTextLayout");
                            var lineMetrics = new DWRITE_LINE_METRICS[1];
                            uint actualLines;
                            Check(VTable<DW_TextLayout_GetLineMetrics>(layout, 59)(layout, lineMetrics, 1, out actualLines), "GetLineMetrics");
                            if (actualLines != 1) throw new Exception("expected 1 line, got " + actualLines);

                            Check(wicCreateBitmap(wic, width, height, ref GUID_WICPixelFormat32bppBGR, WICBitmapCacheOnLoad, out bitmap), "WIC CreateBitmap");
                            var props = new D2D1_RENDER_TARGET_PROPERTIES
                            {
                                type = D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                                pixelFormat = new D2D1_PIXEL_FORMAT { format = DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode = D2D1_ALPHA_MODE_IGNORE },
                                dpiX = 96.0f * scale,
                                dpiY = 96.0f * scale,
                                usage = 0,
                                minLevel = 0,
                            };
                            Check(d2dCreateRt(d2d, bitmap, ref props, out rt), "CreateWicBitmapRenderTarget");

                            VTable<D2D_SetTextAntialiasMode>(rt, 34)(rt, aaMode);
                            VTable<D2D_SetTextRenderingParams>(rt, 36)(rt, rp);

                            var inkColor = new D2D1_COLOR_F
                            {
                                r = Convert.ToSingle(inkArr[0]) / 255.0f,
                                g = Convert.ToSingle(inkArr[1]) / 255.0f,
                                b = Convert.ToSingle(inkArr[2]) / 255.0f,
                                a = 1.0f,
                            };
                            var paperColor = new D2D1_COLOR_F
                            {
                                r = Convert.ToSingle(paperArr[0]) / 255.0f,
                                g = Convert.ToSingle(paperArr[1]) / 255.0f,
                                b = Convert.ToSingle(paperArr[2]) / 255.0f,
                                a = 1.0f,
                            };
                            Check(VTable<D2D_CreateSolidColorBrush>(rt, 8)(rt, ref inkColor, IntPtr.Zero, out brush), "CreateSolidColorBrush");

                            VTable<D2D_BeginDraw>(rt, 48)(rt);
                            VTable<D2D_Clear>(rt, 47)(rt, ref paperColor);
                            var origin = new D2D1_POINT_2F { x = x, y = y - lineMetrics[0].baseline };
                            VTable<D2D_DrawTextLayout>(rt, 28)(rt, origin, layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                            ulong t1, t2;
                            Check(VTable<D2D_EndDraw>(rt, 49)(rt, out t1, out t2), "EndDraw");

                            uint stride = width * 4;
                            byte[] buf = new byte[stride * height];
                            Check(VTable<WIC_CopyPixels>(bitmap, 7)(bitmap, IntPtr.Zero, stride, (uint)buf.Length, buf), "CopyPixels");
                            for (int i = 0; i < buf.Length; i += 4)
                            {
                                byte b = buf[i];
                                buf[i] = buf[i + 2];
                                buf[i + 2] = b;
                                buf[i + 3] = 255;
                            }
                            output.Write(buf, 0, buf.Length);
                        }
                        finally
                        {
                            Release(ref brush);
                            Release(ref rt);
                            Release(ref bitmap);
                            Release(ref layout);
                        }
                    }
                }
            }
            finally
            {
                foreach (var kv in formatCache)
                {
                    IntPtr ptr = kv.Value;
                    Release(ref ptr);
                }
            }

            var ver = Environment.OSVersion.Version;
            Console.WriteLine("DirectWrite on Windows {0}.{1}.{2}, {3}", ver.Major, ver.Minor, ver.Build, modeName);
        }
        finally
        {
            Release(ref fontCol);
            Release(ref fontSet);
            Release(ref builder);
            Release(ref rp);
            Release(ref dw);
            Release(ref d2d);
            Release(ref wic);
        }
    }
}
'@

Add-Type -TypeDefinition $code -ReferencedAssemblies 'System.Drawing', 'System.Web.Extensions'

try {
    if ($args.Count -eq 1 -and $args[0] -eq 'desktop-face') {
        [DWriteReference]::DesktopFace()
    } elseif ($args.Count -eq 1 -and $args[0] -eq 'params') {
        [DWriteReference]::PrintParams()
    } elseif ($args.Count -eq 3 -and ($args[2] -eq 'cleartype' -or $args[2] -eq 'grayscale')) {
        [DWriteReference]::Draw($args[0], $args[1], $args[2])
    } else {
        [Console]::Error.WriteLine("usage: text_reference_dwrite.ps1 <manifest.json> <pixels> <cleartype|grayscale>")
        [Console]::Error.WriteLine("       text_reference_dwrite.ps1 desktop-face")
        exit 1
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.ToString())
    exit 1
}
