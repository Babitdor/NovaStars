use crate::model::{ExecutionConfig, ExecutionProvider};
use crate::types::{CanaryError, Result};
use ort::ep::ExecutionProviderDispatch;
use ort::session::builder::SessionBuilder;

pub fn apply_execution_providers(
    mut builder: SessionBuilder,
    config: &ExecutionConfig,
) -> Result<SessionBuilder> {
    let providers = execution_providers(config)?;
    builder = builder.with_execution_providers(providers)?;
    Ok(builder)
}

fn execution_providers(config: &ExecutionConfig) -> Result<Vec<ExecutionProviderDispatch>> {
    let mut providers = Vec::new();

    match config.execution_provider {
        ExecutionProvider::Cpu => {
            providers.push(cpu_provider());
        }
        ExecutionProvider::Cuda => {
            providers.push(cuda_provider(config.cuda_device_id)?);
            providers.push(cpu_provider());
        }
        ExecutionProvider::TensorRT => {
            providers.push(tensorrt_provider(config.cuda_device_id)?);
            providers.push(cpu_provider());
        }
        ExecutionProvider::DirectML => {
            providers.push(directml_provider()?);
            providers.push(cpu_provider());
        }
        ExecutionProvider::ROCm => {
            providers.push(rocm_provider()?);
            providers.push(cpu_provider());
        }
        ExecutionProvider::OpenVINO => {
            providers.push(openvino_provider()?);
            providers.push(cpu_provider());
        }
        ExecutionProvider::WebGPU => {
            providers.push(webgpu_provider()?);
            providers.push(cpu_provider());
        }
        ExecutionProvider::NNAPI => {
            providers.push(nnapi_provider()?);
            providers.push(cpu_provider());
        }
    }

    Ok(providers)
}

fn cpu_provider() -> ExecutionProviderDispatch {
    ort::ep::CPU::default().build()
}

fn cuda_provider(device_id: i32) -> Result<ExecutionProviderDispatch> {
    #[cfg(feature = "cuda")]
    {
        Ok(ort::ep::CUDA::default().with_device_id(device_id).build())
    }
    #[cfg(not(feature = "cuda"))]
    {
        let _ = device_id;
        Err(CanaryError::ModelError(
            "CUDA execution provider not enabled; build with feature \"cuda\"".into(),
        ))
    }
}

fn tensorrt_provider(device_id: i32) -> Result<ExecutionProviderDispatch> {
    #[cfg(feature = "tensorrt")]
    {
        Ok(ort::ep::TensorRT::default().with_device_id(device_id).build())
    }
    #[cfg(not(feature = "tensorrt"))]
    {
        let _ = device_id;
        Err(CanaryError::ModelError(
            "TensorRT execution provider not enabled; build with feature \"tensorrt\"".into(),
        ))
    }
}

fn directml_provider() -> Result<ExecutionProviderDispatch> {
    #[cfg(feature = "directml")]
    {
        Ok(ort::ep::DirectML::default().build())
    }
    #[cfg(not(feature = "directml"))]
    {
        Err(CanaryError::ModelError(
            "DirectML execution provider not enabled; build with feature \"directml\"".into(),
        ))
    }
}

fn rocm_provider() -> Result<ExecutionProviderDispatch> {
    #[cfg(feature = "rocm")]
    {
        Ok(ort::ep::ROCm::default().build())
    }
    #[cfg(not(feature = "rocm"))]
    {
        Err(CanaryError::ModelError(
            "ROCm execution provider not enabled; build with feature \"rocm\"".into(),
        ))
    }
}

fn openvino_provider() -> Result<ExecutionProviderDispatch> {
    #[cfg(feature = "openvino")]
    {
        Ok(ort::ep::OpenVINO::default().build())
    }
    #[cfg(not(feature = "openvino"))]
    {
        Err(CanaryError::ModelError(
            "OpenVINO execution provider not enabled; build with feature \"openvino\"".into(),
        ))
    }
}

fn webgpu_provider() -> Result<ExecutionProviderDispatch> {
    #[cfg(feature = "webgpu")]
    {
        Ok(ort::ep::WebGPU::default().build())
    }
    #[cfg(not(feature = "webgpu"))]
    {
        Err(CanaryError::ModelError(
            "WebGPU execution provider not enabled; build with feature \"webgpu\"".into(),
        ))
    }
}

fn nnapi_provider() -> Result<ExecutionProviderDispatch> {
    #[cfg(feature = "nnapi")]
    {
        Ok(ort::ep::NNAPI::default().build())
    }
    #[cfg(not(feature = "nnapi"))]
    {
        Err(CanaryError::ModelError(
            "NNAPI execution provider not enabled; build with feature \"nnapi\"".into(),
        ))
    }
}
