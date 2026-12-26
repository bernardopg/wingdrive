//! Job macro implementation

use proc_macro::TokenStream;
use quote::quote;
use syn::{
	parse::{Parse, ParseStream},
	parse_macro_input, FnArg, ItemFn, LitStr, Token, Type,
};

/// Struct for parsing job macro arguments
struct JobArgs {
	name: Option<String>,
}

impl Parse for JobArgs {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		if input.is_empty() {
			return Ok(JobArgs { name: None });
		}

		// Try to parse as name = "value"
		if input.peek(syn::Ident) {
			let ident: syn::Ident = input.parse()?;
			if ident == "name" {
				input.parse::<Token![=]>()?;
				let lit: LitStr = input.parse()?;
				return Ok(JobArgs {
					name: Some(lit.value()),
				});
			}
		}

		// Try to parse as direct string literal
		if input.peek(LitStr) {
			let lit: LitStr = input.parse()?;
			return Ok(JobArgs {
				name: Some(lit.value()),
			});
		}

		Ok(JobArgs { name: None })
	}
}

pub fn job_impl(args: TokenStream, input: TokenStream) -> TokenStream {
	let input_fn = parse_macro_input!(input as ItemFn);

	// Parse job name from args using proper syn parsing
	let job_args = parse_macro_input!(args as JobArgs);
	let job_name = job_args.name;

	// Extract function info
	let fn_name = &input_fn.sig.ident;
	let is_async = input_fn.sig.asyncness.is_some();

	// Generate FFI export name
	let export_name = syn::Ident::new(&format!("execute_{}", fn_name), fn_name.span());

	// Expected signature: fn name(ctx: &JobContext, state: &mut State) -> Result<()>
	let Some(state_type) = extract_state_type(&input_fn) else {
		return syn::Error::new_spanned(
			&input_fn.sig,
			"a job takes (ctx: &JobContext, state: &mut State)",
		)
		.to_compile_error()
		.into();
	};
	let call = if is_async {
		quote!(::wingdrive_sdk::job_context::block_on(#fn_name(ctx, state)))
	} else {
		quote!(#fn_name(ctx, state))
	};

	// Generate registration function if job name is provided
	let registration_fn = if let Some(ref name) = job_name {
		let export_name_str = export_name.to_string();
		let register_fn_name = syn::Ident::new(&format!("__register_{}", fn_name), fn_name.span());

		quote! {
			// Generate a registration helper function
			// This will be called by plugin_init
			#[doc(hidden)]
			pub fn #register_fn_name() -> (&'static str, &'static str, bool) {
				(#name, #export_name_str, true)
			}
		}
	} else {
		quote! {}
	};

	let expanded = quote! {
		#input_fn

		// Registration helper function
		#registration_fn

		#[no_mangle]
		pub extern "C" fn #export_name(
			ctx_json_ptr: u32,
			ctx_json_len: u32,
			state_json_ptr: u32,
			state_json_len: u32,
		) -> i32 {
			// The host allocated both arguments for this call.
			unsafe {
				::wingdrive_sdk::job_context::run_export::<#state_type>(
					ctx_json_ptr,
					ctx_json_len,
					state_json_ptr,
					state_json_len,
					|ctx, state| #call,
				)
			}
		}
	};

	TokenStream::from(expanded)
}

/// The `State` of the second parameter, `state: &mut State`.
fn extract_state_type(input_fn: &ItemFn) -> Option<Type> {
	if input_fn.sig.inputs.len() != 2 {
		return None;
	}
	match input_fn.sig.inputs.last()? {
		FnArg::Typed(state) => match &*state.ty {
			Type::Reference(reference) if reference.mutability.is_some() => {
				Some((*reference.elem).clone())
			}
			_ => None,
		},
		FnArg::Receiver(_) => None,
	}
}
