cmake_minimum_required(VERSION 3.16)

project(act_cvi_sg2002_infer C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

set(TPU_SDK_ROOT "" CACHE PATH "Path to tpu-sdk-sg200x")
set(SG2002_ARCH_FLAGS "-mcpu=c906fdv -march=rv64imafdcv0p7xthead -mcmodel=medany -mabi=lp64d"
    CACHE STRING "SG2002 C906/XThead compiler flags")

if(NOT TPU_SDK_ROOT)
  message(FATAL_ERROR "Set -DTPU_SDK_ROOT=/path/to/tpu-sdk-sg200x")
endif()

set(STB_DIR "${CMAKE_CURRENT_LIST_DIR}/third_party/stb")
if(NOT EXISTS "${STB_DIR}/stb_image.h")
  set(STB_DIR "${CMAKE_CURRENT_LIST_DIR}/../../../act-starryos-qemu-infer/deploy/cpp_onnxruntime/third_party/stb")
endif()
if(NOT EXISTS "${STB_DIR}/stb_image.h")
  set(STB_DIR "${CMAKE_CURRENT_LIST_DIR}/../../../proj57/deploy/cpp_onnxruntime/third_party/stb")
endif()
if(NOT EXISTS "${STB_DIR}/stb_image.h")
  message(FATAL_ERROR "stb_image.h not found; expected under ${STB_DIR}")
endif()

add_library(act_cvi_infer_obj OBJECT src/act_cvi_infer.cpp)
target_include_directories(act_cvi_infer_obj PRIVATE
  "${TPU_SDK_ROOT}/include"
  "${STB_DIR}"
)
target_compile_options(act_cvi_infer_obj PRIVATE -Os -ffunction-sections -fdata-sections -Wall -Wextra)
separate_arguments(SG2002_ARCH_FLAGS_LIST NATIVE_COMMAND "${SG2002_ARCH_FLAGS}")
target_compile_options(act_cvi_infer_obj PRIVATE ${SG2002_ARCH_FLAGS_LIST})

add_executable(act_cvi_infer $<TARGET_OBJECTS:act_cvi_infer_obj>)
target_link_directories(act_cvi_infer PRIVATE "${TPU_SDK_ROOT}/lib")
target_link_libraries(act_cvi_infer PRIVATE cviruntime cvikernel cvimath z)
target_link_options(act_cvi_infer PRIVATE -Wl,--gc-sections)
target_link_options(act_cvi_infer PRIVATE -static-libstdc++ -static-libgcc)
target_link_options(act_cvi_infer PRIVATE ${SG2002_ARCH_FLAGS_LIST})

set_target_properties(act_cvi_infer PROPERTIES
  BUILD_WITH_INSTALL_RPATH TRUE
  BUILD_RPATH "$ORIGIN/../lib"
  INSTALL_RPATH "$ORIGIN/../lib"
)
