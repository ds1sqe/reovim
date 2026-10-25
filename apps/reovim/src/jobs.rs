//! Hosted binding for the Client's owned-work service.

use reovim_client::{Error, jobs::Work};

type Producer = fn(Vec<u8>) -> Result<Vec<u8>, Error>;

struct Running(reovim_host::job::Job<Result<Vec<u8>, Error>>);

impl Work for Running {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        match self.0.poll() {
            Ok(result) => result,
            Err(error) => Some(Err(mapped(error))),
        }
    }
}

pub fn start(
    producer: Producer,
    input: Vec<u8>,
) -> Result<Box<dyn Work>, Error> {
    let job = reovim_host::job::start(input.len(), move || producer(input))
        .map_err(mapped)?;
    Ok(Box::new(Running(job)))
}

const fn mapped(error: reovim_host::Error) -> Error {
    match error {
        reovim_host::Error::Unsupported => Error::Unsupported,
        _ => Error::Busy,
    }
}
