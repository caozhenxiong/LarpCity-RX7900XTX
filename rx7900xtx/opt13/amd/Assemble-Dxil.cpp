// Reassemble an offline DXIL experiment and run Microsoft's DXIL validator.
#include <windows.h>
#include <dxcapi.h>
#include <wrl/client.h>

#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>

using Microsoft::WRL::ComPtr;

static void check(HRESULT hr, const char* message) {
    if (FAILED(hr)) {
        std::cerr << message << " returned 0x" << std::hex << hr << '\n';
        throw std::runtime_error(message);
    }
}

static void check_result(IDxcOperationResult* result, const char* message) {
    HRESULT status = E_FAIL;
    check(result->GetStatus(&status), "GetStatus");
    if (FAILED(status)) {
        ComPtr<IDxcBlobEncoding> errors;
        if (SUCCEEDED(result->GetErrorBuffer(&errors)) && errors) {
            std::cerr.write(static_cast<const char*>(errors->GetBufferPointer()), errors->GetBufferSize());
        }
        check(status, message);
    }
}

int wmain(int argc, wchar_t** argv) {
    if (argc != 4) {
        std::cerr << "usage: Assemble-Dxil <dxcompiler.dll> <input.ll> <output.dxil>\n";
        return 2;
    }
    try {
        const auto dll = std::filesystem::absolute(argv[1]);
        // Keep the library loaded until its COM objects have been released.
        const auto module = LoadLibraryExW(dll.c_str(), nullptr,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        if (!module) check(HRESULT_FROM_WIN32(GetLastError()), "LoadLibraryExW");
        const auto create = reinterpret_cast<DxcCreateInstanceProc>(GetProcAddress(module, "DxcCreateInstance"));
        if (!create) check(HRESULT_FROM_WIN32(GetLastError()), "GetProcAddress");

        ComPtr<IDxcUtils> utils;
        ComPtr<IDxcAssembler> assembler;
        ComPtr<IDxcValidator> validator;
        check(create(CLSID_DxcUtils, IID_PPV_ARGS(&utils)), "Create DXC utilities");
        check(create(CLSID_DxcAssembler, IID_PPV_ARGS(&assembler)), "Create DXIL assembler");
        check(create(CLSID_DxcValidator, IID_PPV_ARGS(&validator)), "Create DXIL validator");
        ComPtr<IDxcBlobEncoding> source;
        UINT32 encoding = DXC_CP_UTF8;
        check(utils->LoadFile(argv[2], &encoding, &source), "Load source");
        ComPtr<IDxcOperationResult> result;
        check(assembler->AssembleToContainer(source.Get(), &result), "Assemble DXIL");
        check_result(result.Get(), "Assemble DXIL");
        ComPtr<IDxcBlob> assembled;
        check(result->GetResult(&assembled), "Get assembled DXIL");
        result.Reset();
        check(validator->Validate(assembled.Get(), DxcValidatorFlags_InPlaceEdit, &result), "Validate DXIL");
        check_result(result.Get(), "Validate DXIL");

        std::ofstream output(std::filesystem::path(argv[3]), std::ios::binary);
        output.write(static_cast<const char*>(assembled->GetBufferPointer()), assembled->GetBufferSize());
        if (!output) throw std::runtime_error("could not write the validated container");
        std::cout << "Validated " << assembled->GetBufferSize() << " bytes\n";
        return 0;
    } catch (const std::exception& error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
